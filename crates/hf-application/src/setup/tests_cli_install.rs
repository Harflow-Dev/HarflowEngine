//! Install, dry-run and uninstall for Claude Code, Codex and Antigravity over scripted commands.
//! Runner faults are in `tests_cli_faults`.
use super::{
    install::uninstall,
    port::RunOutcome,
    tests::Fake,
    tests_install::{ask, run_install, with_server},
};
use hf_domain::setup::{
    client::ClientId,
    outcome::{ClientResult, Status},
};

const PATH_ENV: &str = "/s:/c:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const ADD: &str = "claude mcp add harflow -s user -e PATH=/s:/c:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin -- /s/harflow-server";
const COLLISION: &str = "MCP server harflow already exists in user config\n";
const ABSENT: &str = "No MCP server named \"harflow\" in user scope\n";

pub(super) fn out(exit: i32, stdout: &str) -> RunOutcome {
    RunOutcome {
        exit: Some(exit),
        stdout: stdout.as_bytes().to_vec(),
        ..RunOutcome::default()
    }
}

pub(super) fn rig(client: ClientId, replies: Vec<RunOutcome>) -> Fake {
    let binary = match client {
        ClientId::ClaudeCode => "claude",
        ClientId::Codex => "codex",
        _ => "agy",
    };
    let fake = with_server().tool(binary, &format!("/c/{binary}"));
    fake.scripted.borrow_mut().extend(replies);
    fake
}

pub(super) fn install_row(fake: &Fake, client: ClientId, dry_run: bool) -> ClientResult {
    run_install(fake, &[client], dry_run).results.remove(0)
}

pub(super) fn remove_row(fake: &Fake, client: ClientId) -> ClientResult {
    uninstall(fake, &ask(&[client], &[], false))
        .results
        .remove(0)
}

pub(super) fn argv_log(fake: &Fake) -> Vec<String> {
    fake.runs
        .borrow()
        .iter()
        .map(|run| run.argv.join(" "))
        .collect()
}

#[test]
fn each_client_adds_from_home_with_stdin_closed_and_a_sixty_second_limit() {
    for (client, line, hint) in [
        (
            ClientId::ClaudeCode,
            ADD.to_owned(),
            "~/.claude.json, user scope",
        ),
        (
            ClientId::Codex,
            format!("codex mcp add harflow --env PATH={PATH_ENV} -- /s/harflow-server"),
            "~/.codex/config.toml",
        ),
        (
            ClientId::Antigravity,
            format!("agy mcp add --env PATH={PATH_ENV} harflow -- /s/harflow-server"),
            "~/.gemini/config/mcp_config.json",
        ),
    ] {
        let fake = rig(client, vec![out(0, "")]);
        let row = install_row(&fake, client, false);
        assert_eq!(row.status, Status::Applied);
        assert_eq!(row.detail, format!("add command succeeded ({hint})"));
        assert_eq!(row.steps, std::slice::from_ref(&line));
        let runs = fake.runs.borrow();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].cwd.as_deref(), Some("/h"));
        assert!(runs[0].stdin_null);
        assert_eq!(runs[0].timeout_seconds, 60);
        assert_eq!(runs[0].argv.join(" "), line);
    }
}

#[test]
fn a_dry_run_runs_nothing_and_writes_nothing() {
    for client in [ClientId::ClaudeCode, ClientId::Codex, ClientId::Antigravity] {
        let fake = rig(client, vec![out(1, COLLISION)]);
        let row = install_row(&fake, client, true);
        assert_eq!(row.status, Status::Previewed);
        assert!(row.detail.starts_with("would run: "), "{}", row.detail);
        assert!(fake.runs.borrow().is_empty());
        assert!(fake.writes.borrow().is_empty() && fake.copies.borrow().is_empty());
    }
}

#[test]
fn a_dry_run_of_an_absent_client_still_previews_with_a_note() {
    let fake = with_server();
    let row = install_row(&fake, ClientId::Codex, true);
    assert_eq!(row.status, Status::Previewed);
    assert_eq!(row.diagnostics, ["note: `codex` is not on PATH"]);
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn a_failing_add_reports_the_exit_and_the_tail() {
    let fake = rig(ClientId::Codex, vec![out(2, "  denied \n")]);
    let row = install_row(&fake, ClientId::Codex, false);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Failed, "add command failed (exit 2)")
    );
    assert_eq!(row.diagnostics, ["denied"]);
}

#[test]
fn a_launch_error_reads_as_exit_none_with_the_launch_text() {
    let launch = RunOutcome {
        launch_error: Some("could not run claude: [Errno 2] No such file".into()),
        ..RunOutcome::default()
    };
    let fake = rig(ClientId::ClaudeCode, vec![launch]);
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Failed, "add command failed (exit None)")
    );
    assert_eq!(
        row.diagnostics,
        ["could not run claude: [Errno 2] No such file"]
    );
}

#[test]
fn claude_code_replaces_an_entry_with_remove_then_add() {
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(0, ""), out(0, "")],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Applied);
    assert_eq!(
        row.detail,
        "replaced the existing entry; add command succeeded (~/.claude.json, user scope)"
    );
    assert_eq!(row.steps.len(), 3);
    assert_eq!(
        argv_log(&fake),
        [ADD, "claude mcp remove harflow -s user", ADD].map(str::to_owned)
    );
}

#[test]
fn a_collision_whose_removal_finds_nothing_adds_again_and_says_the_entry_was_gone() {
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(1, ABSENT), out(0, "")],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Applied);
    assert_eq!(
        row.detail,
        "the reported entry was already gone; add command succeeded (~/.claude.json, user scope)"
    );
}

#[test]
fn a_replacement_that_cannot_remove_stops_before_adding() {
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(3, "locked\n")],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.detail,
        "an entry already existed and could not be removed (exit 3); no replacement was attempted"
    );
    assert_eq!(row.diagnostics, ["locked"]);
    assert_eq!(fake.runs.borrow().len(), 2);
}

#[test]
fn a_replacement_add_that_fails_says_to_assume_nothing_is_registered() {
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(0, ""), out(1, COLLISION)],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.detail,
        "the previous entry was removed and the replacement failed (exit 1) \u{2014} assume harflow_mcp is NOT registered with Claude Code"
    );
    assert_eq!(
        row.diagnostics,
        [
            format!("restore it with: {ADD}"),
            COLLISION.trim().to_owned()
        ]
    );
}

#[test]
fn other_exits_with_collision_text_are_not_replaced() {
    for exit in [0, 2] {
        let fake = rig(ClientId::ClaudeCode, vec![out(exit, COLLISION)]);
        let row = install_row(&fake, ClientId::ClaudeCode, false);
        assert_eq!(
            row.status,
            if exit == 0 {
                Status::Applied
            } else {
                Status::Failed
            }
        );
        assert_eq!(fake.runs.borrow().len(), 1);
    }
    for client in [ClientId::Codex, ClientId::Antigravity] {
        let fake = rig(client, vec![out(1, COLLISION)]);
        assert_eq!(install_row(&fake, client, false).status, Status::Failed);
        assert_eq!(fake.runs.borrow().len(), 1);
    }
}

#[test]
fn undecodable_output_after_a_removal_fails_the_row_with_the_restore_line() {
    let bad = RunOutcome {
        exit: Some(0),
        stdout: vec![0xff],
        ..RunOutcome::default()
    };
    let fake = rig(ClientId::ClaudeCode, vec![out(1, COLLISION), bad.clone()]);
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Failed);
    assert!(
        row.detail
            .starts_with("'utf-8' codec can't decode byte 0xff"),
        "{}",
        row.detail
    );
    assert_eq!(
        row.diagnostics,
        [format!("if it is gone, restore it with: {ADD}")]
    );
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(0, ""), bad],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.diagnostics, [format!("restore it with: {ADD}")]);
    assert!(row.steps.is_empty());
}
