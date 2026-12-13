//! Install, dry-run and uninstall over a fake port: the Claude desktop app's file editing, the
//! orchestration rules shared with Cursor, and the warnings. Cursor's own steps are in
//! `tests_install_cursor`.
use super::{
    install::{InstallReport, MISSING_SERVER, Request, install},
    port::{CopyOutcome, FileRead, RunOutcome},
    tests::{Fake, compact},
};
use hf_domain::{
    setup::{
        client::ClientId,
        config_edit::server_entry,
        outcome::{ClientResult, Status},
    },
    workflow::json::{Json, JsonObject},
};
use std::collections::VecDeque;

pub(super) const DESKTOP: &str = "/h/Library/Application Support/Claude/claude_desktop_config.json";
const SERVER: &str = "/s/harflow-server";
const PATH_ENV: &str = "/s:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

pub(super) fn object(pairs: Vec<(&str, Json)>) -> Json {
    Json::Object(JsonObject::from_entries(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

pub(super) fn with_server() -> Fake {
    Fake::new().tool("harflow-server", SERVER)
}

pub(super) fn merged(config: Vec<(&str, Json)>) -> String {
    let servers = object(vec![("harflow", server_entry(SERVER, PATH_ENV))]);
    let mut all = config;
    all.push(("mcpServers", servers));
    format!("{}\n", compact(&object(all)))
}

pub(super) fn ask<'a>(
    selected: &'a [ClientId],
    named: &'a [ClientId],
    dry_run: bool,
) -> Request<'a> {
    Request {
        selected,
        named,
        desktop_config: None,
        dry_run,
    }
}

pub(super) fn run_install(fake: &Fake, selected: &[ClientId], dry_run: bool) -> InstallReport {
    install(fake, &ask(selected, &[], dry_run)).unwrap()
}

fn only(report: InstallReport) -> ClientResult {
    assert_eq!(report.results.len(), 1);
    report.results.into_iter().next().unwrap()
}

#[test]
fn a_missing_server_is_a_setup_error_before_anything_runs() {
    let fake = Fake::new();
    let outcome = install(&fake, &ask(&[ClientId::ClaudeDesktop], &[], false));
    assert_eq!(outcome, Err(MISSING_SERVER.to_owned()));
    assert!(fake.writes.borrow().is_empty() && fake.runs.borrow().is_empty());
}

#[test]
fn a_fresh_desktop_install_writes_the_entry_and_makes_no_backup() {
    let fake = with_server();
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(row.status, Status::Applied);
    assert_eq!(row.detail, format!("wrote {DESKTOP}"));
    assert!(row.diagnostics.is_empty());
    assert!(fake.copies.borrow().is_empty());
    assert_eq!(
        *fake.writes.borrow(),
        [(DESKTOP.to_owned(), merged(Vec::new()).into_bytes())]
    );
}

#[test]
fn an_existing_config_is_merged_and_backed_up_under_the_first_free_name() {
    let before = object(vec![("z", Json::int(1))]);
    let fake = with_server().json_file(DESKTOP, before);
    fake.copy_replies.borrow_mut().extend([
        CopyOutcome::Exists,
        CopyOutcome::Exists,
        CopyOutcome::Done,
    ]);
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    let names: Vec<String> = fake.copies.borrow().iter().map(|c| c.1.clone()).collect();
    let stem = format!("{DESKTOP}.bak-20261213-000000");
    assert_eq!(
        names,
        [stem.clone(), format!("{stem}.1"), format!("{stem}.2")]
    );
    assert_eq!(
        row.diagnostics,
        [format!("backed up previous config to {stem}.2")]
    );
    let written = String::from_utf8(fake.writes.borrow()[0].1.clone()).unwrap();
    assert_eq!(written, merged(vec![("z", Json::int(1))]));
}

#[test]
fn a_hundred_taken_backup_names_fail_before_any_write() {
    let fake = with_server().json_file(DESKTOP, object(Vec::new()));
    fake.copy_replies
        .borrow_mut()
        .extend(std::iter::repeat_n(CopyOutcome::Exists, 100));
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.detail,
        format!("could not find an unused backup name beside {DESKTOP}")
    );
    assert_eq!(fake.copies.borrow().len(), 100);
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn a_backup_failure_aborts_before_the_replacement() {
    let fake = with_server().json_file(DESKTOP, object(Vec::new()));
    fake.copy_replies
        .borrow_mut()
        .push_back(CopyOutcome::Failed(
            "[Errno 13] Permission denied: 'x'".into(),
        ));
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(row.detail, "[Errno 13] Permission denied: 'x'");
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn a_changed_file_writes_nothing_and_says_how_to_retry() {
    for third in [FileRead::Text("changed".into()), FileRead::Missing] {
        let fake = with_server().json_file(DESKTOP, object(Vec::new()));
        let text = compact(&object(Vec::new()));
        fake.queued.borrow_mut().insert(
            DESKTOP.into(),
            VecDeque::from([FileRead::Text(text.clone()), FileRead::Text(text), third]),
        );
        let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
        assert_eq!(row.status, Status::Failed);
        assert_eq!(
            row.detail,
            format!("{DESKTOP} changed while it was being edited — nothing was written")
        );
        assert_eq!(
            row.diagnostics,
            ["Quit the Claude desktop app and try again."]
        );
        assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
    }
}

#[test]
fn a_failed_replacement_is_a_failed_row_with_its_first_line() {
    let mut fake = with_server();
    fake.write_error = Some("[Errno 13] Permission denied: 'tmp'\nmore".into());
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(row.status, Status::Failed);
    assert_eq!(row.detail, "[Errno 13] Permission denied: 'tmp'");
}

#[test]
fn an_unreadable_config_and_one_that_is_not_json_are_refused_unwritten() {
    let mut fake = with_server();
    fake.files.insert(
        DESKTOP.into(),
        FileRead::Failed("[Errno 13] Permission denied".into()),
    );
    assert_eq!(
        only(run_install(&fake, &[ClientId::ClaudeDesktop], false)).detail,
        "[Errno 13] Permission denied"
    );
    let fake = with_server().file(DESKTOP, "bad");
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(
        row.detail,
        format!(
            "{DESKTOP} is not valid JSON (bad json). Refusing to overwrite it — fix or move it first."
        )
    );
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn a_servers_value_that_is_not_an_object_is_refused() {
    let before = object(vec![("mcpServers", Json::Array(Vec::new()))]);
    let fake = with_server().json_file(DESKTOP, before);
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(
        row.detail,
        "existing 'mcpServers' is not a JSON object. Refusing to touch it."
    );
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn a_dry_run_describes_the_merge_and_changes_nothing() {
    let fake = with_server().json_file(DESKTOP, object(vec![("z", Json::int(1))]));
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], true));
    assert_eq!(row.status, Status::Previewed);
    assert_eq!(row.detail, format!("would write {DESKTOP}"));
    let want = merged(vec![("z", Json::int(1))]);
    assert_eq!(row.diagnostics, [want.trim_end()]);
    assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn a_dry_run_preview_error_is_a_failed_row() {
    let fake = with_server().file(DESKTOP, "[]");
    let row = only(run_install(&fake, &[ClientId::ClaudeDesktop], true));
    assert_eq!(row.status, Status::Failed);
    assert!(
        row.detail
            .ends_with("does not contain a JSON object. Refusing to overwrite it.")
    );
}

#[test]
fn desktop_on_an_unknown_platform_is_skipped_unless_named() {
    let mut fake = with_server();
    fake.platform = "win32".into();
    let skipped = only(run_install(&fake, &[ClientId::ClaudeDesktop], false));
    assert_eq!(skipped.status, Status::Skipped);
    assert_eq!(
        skipped.detail,
        "no known Claude desktop config location for platform 'win32'."
    );
    let named = install(
        &fake,
        &ask(
            &[ClientId::ClaudeDesktop],
            &[ClientId::ClaudeDesktop],
            false,
        ),
    );
    assert_eq!(only(named.unwrap()).status, Status::Failed);
    let preview = only(run_install(&fake, &[ClientId::ClaudeDesktop], true));
    assert_eq!(preview.status, Status::Failed);
}

#[test]
fn a_clients_fault_stays_its_own_row() {
    let mut fake = with_server().tool("cursor-agent", "/c/cursor-agent");
    fake.files
        .insert(DESKTOP.into(), FileRead::Failed("boom".into()));
    let version = RunOutcome {
        exit: Some(0),
        stdout: b"2026.10.22-27dcf5f\n".to_vec(),
        ..RunOutcome::default()
    };
    fake.scripted
        .borrow_mut()
        .extend([version.clone(), version.clone(), version]);
    let report = run_install(&fake, &[ClientId::ClaudeDesktop, ClientId::Cursor], false);
    let statuses: Vec<Status> = report.results.iter().map(|row| row.status).collect();
    assert_eq!(statuses, [Status::Failed, Status::Applied]);
}

#[test]
fn the_warnings_name_a_virtualenv_and_each_absent_agent_cli() {
    let fake = Fake::new()
        .tool("harflow-server", "/p/.venv/bin/harflow-server")
        .tool("codex", "/c/codex")
        .tool("git", "/usr/bin/git");
    let report = run_install(&fake, &[], false);
    assert!(report.ephemeral);
    assert_eq!(
        report.absent_clis,
        ["claude", "opencode", "vibe", "agy", "cursor-agent"]
    );
    let durable = with_server().tool("git", "/usr/bin/git");
    assert!(!run_install(&durable, &[], false).ephemeral);
    let site = Fake::new().tool("harflow-server", "/p/site-packages/x/harflow-server");
    assert!(run_install(&site, &[], false).ephemeral);
}
