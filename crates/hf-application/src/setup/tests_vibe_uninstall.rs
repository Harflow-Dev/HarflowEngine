//! Mistral Vibe's uninstall (the backup that comes before the command) and opencode's manual
//! removal, and runs that mix clients.
use super::{
    install::{install, uninstall},
    port::{CopyOutcome, FileRead},
    tests::Fake,
    tests_cli_faults::classes,
    tests_cli_install::{argv_log, out, remove_row},
    tests_install::{ask, object, with_server},
    tests_vibe_flow::{ABSENT, ALREADY, BACKUP, CONFIG, NOTE, REMOVE, REMOVED, rig, with_config},
};
use hf_domain::setup::{
    client::ClientId,
    outcome::{Status, install_exit_code, uninstall_exit_code},
};

#[test]
fn an_uninstall_backs_up_first_and_names_the_backup_on_every_outcome() {
    let cases = [
        (out(0, REMOVED), Status::Removed, vec![]),
        (out(0, ABSENT), Status::NotInstalled, vec![]),
        (out(0, "huh\n"), Status::Unknown, vec!["huh"]),
        (out(2, "bad\n"), Status::Failed, vec!["bad"]),
        (out(2, ""), Status::Failed, vec![]),
    ];
    for (reply, status, tail) in cases {
        let fake = with_config(rig(vec![reply]));
        let row = remove_row(&fake, ClientId::Vibe);
        assert_eq!(row.status, status);
        let mut want: Vec<String> = tail.into_iter().map(str::to_owned).collect();
        want.push(NOTE.to_owned());
        assert_eq!(row.diagnostics, want);
        assert_eq!(row.steps, [REMOVE]);
        assert_eq!(
            *fake.copies.borrow(),
            [(CONFIG.to_owned(), BACKUP.to_owned())]
        );
        assert_eq!(argv_log(&fake), [REMOVE]);
        assert!(fake.writes.borrow().is_empty());
    }
}

#[test]
fn a_backup_failure_fails_the_row_and_vibe_is_not_run() {
    let fake = with_config(rig(vec![out(0, REMOVED)]));
    fake.copy_replies
        .borrow_mut()
        .push_back(CopyOutcome::Failed(
            "[Errno 13] Permission denied: 'x'".into(),
        ));
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Failed, "[Errno 13] Permission denied: 'x'")
    );
    assert!(row.steps.is_empty() && row.diagnostics.is_empty());
    assert!(fake.runs.borrow().is_empty());
    let fake = with_config(rig(vec![out(0, REMOVED)]));
    fake.copy_replies
        .borrow_mut()
        .extend(std::iter::repeat_n(CopyOutcome::Exists, 100));
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(
        row.detail,
        format!("could not find an unused backup name beside {CONFIG}")
    );
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn a_missing_config_means_no_backup_and_no_note() {
    let fake = rig(vec![out(0, ABSENT)]);
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::NotInstalled, "nothing registered")
    );
    assert!(row.diagnostics.is_empty());
    assert!(fake.copies.borrow().is_empty());
    assert_eq!(fake.runs.borrow().len(), 1);
}

#[test]
fn the_backup_follows_vibe_home_and_a_taken_name_gets_a_suffix() {
    let mut fake = rig(vec![out(0, REMOVED)]).file("/v/config.toml", "x");
    fake.env
        .insert("VIBE_HOME".into(), super::port::EnvValue::Utf8("/v".into()));
    fake.copy_replies
        .borrow_mut()
        .push_back(CopyOutcome::Exists);
    let row = remove_row(&fake, ClientId::Vibe);
    assert_eq!(
        row.diagnostics,
        [
            "backed up /v/config.toml to /v/config.toml.bak-20261213-000000.1 first (vibe mcp remove strips comments)"
        ]
    );
}

#[test]
fn an_untrusted_uninstall_is_unknown_with_the_reason_and_the_backup_note() {
    let bases = [out(0, REMOVED), out(0, ABSENT), out(2, REMOVED)];
    for base in bases {
        for (why, fault) in classes() {
            let fake = with_config(rig(vec![fault(base.clone())]));
            let row = remove_row(&fake, ClientId::Vibe);
            assert_eq!(row.status, Status::Unknown, "{why}");
            assert!(row.detail.contains("could not be confirmed"));
            assert_eq!(row.diagnostics, [why.to_owned(), NOTE.to_owned()]);
            assert_eq!(fake.copies.borrow().len(), 1);
        }
    }
}

fn opencode_rig(files: &[(&str, &str)]) -> Fake {
    let mut fake = with_server().tool("opencode", "/c/opencode");
    for (name, text) in files {
        let value = match *text {
            "has" => object(vec![("mcp", object(vec![("harflow", object(Vec::new()))]))]),
            "other" => object(vec![("mcp", object(vec![("other", object(Vec::new()))]))]),
            _ => object(Vec::new()),
        };
        fake = if matches!(*text, "has" | "other" | "empty") {
            fake.json_file(&format!("/h/.config/opencode/{name}"), value)
        } else {
            fake.file(&format!("/h/.config/opencode/{name}"), text)
        };
    }
    fake
}

#[test]
fn opencode_uninstall_names_the_files_and_never_runs_opencode() {
    let fake = opencode_rig(&[
        ("config.json", "has"),
        ("opencode.json", "other"),
        ("opencode.jsonc", "has"),
    ]);
    let row = remove_row(&fake, ClientId::Opencode);
    assert_eq!(row.status, Status::Skipped);
    assert_eq!(
        row.detail,
        "opencode has no `mcp remove`; remove `mcp.harflow` manually from /h/.config/opencode/config.json, /h/.config/opencode/opencode.jsonc"
    );
    assert!(row.steps.is_empty() && row.diagnostics.is_empty());
    assert!(fake.runs.borrow().is_empty() && fake.writes.borrow().is_empty());
    for files in [
        vec![],
        vec![("opencode.json", "other")],
        vec![("config.json", " \n")],
    ] {
        let row = remove_row(&opencode_rig(&files), ClientId::Opencode);
        assert_eq!(
            (row.status, row.detail.as_str()),
            (Status::NotInstalled, "nothing registered")
        );
    }
}

#[test]
fn opencode_uninstall_fails_on_a_file_it_cannot_read_and_still_never_runs_it() {
    let fake = opencode_rig(&[("config.json", "bad")]);
    let row = remove_row(&fake, ClientId::Opencode);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (
            Status::Failed,
            "/h/.config/opencode/config.json could not be parsed (bad json)"
        )
    );
    let fake = opencode_rig(&[("opencode.json", "[]")]);
    assert_eq!(
        remove_row(&fake, ClientId::Opencode).detail,
        "/h/.config/opencode/opencode.json does not contain a JSON object"
    );
    let mut fake = opencode_rig(&[]);
    fake.files.insert(
        "/h/.config/opencode/config.json".into(),
        FileRead::Failed("[Errno 13] Permission denied: 'x'".into()),
    );
    assert_eq!(remove_row(&fake, ClientId::Opencode).status, Status::Failed);
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn an_absent_opencode_cli_is_skipped_or_failed_on_uninstall_even_though_it_is_never_run() {
    let fake = with_server().file("/h/.config/opencode/config.json", "x");
    let report = uninstall(&fake, &ask(&[ClientId::Opencode], &[], false));
    assert_eq!(report.results[0].status, Status::Skipped);
    assert_eq!(report.results[0].detail, "`opencode` is not on PATH");
    let named = uninstall(
        &fake,
        &ask(&[ClientId::Opencode], &[ClientId::Opencode], false),
    );
    assert_eq!(named.results[0].status, Status::Failed);
}

#[test]
fn a_mixed_install_keeps_going_after_a_failure_and_keeps_earlier_changes() {
    let fake = with_server()
        .tool("codex", "/c/codex")
        .tool("opencode", "/c/opencode")
        .tool("vibe", "/c/vibe");
    fake.scripted.borrow_mut().extend([
        out(0, ""),
        out(4, "no\n"),
        out(0, ALREADY),
        out(0, REMOVED),
        out(0, ""),
    ]);
    let selected = [ClientId::Codex, ClientId::Opencode, ClientId::Vibe];
    let report = install(&fake, &ask(&selected, &[], false)).unwrap();
    let statuses: Vec<Status> = report.results.iter().map(|row| row.status).collect();
    assert_eq!(statuses, [Status::Applied, Status::Failed, Status::Unknown]);
    assert_eq!(fake.runs.borrow().len(), 5);
    assert_eq!(install_exit_code(&report.results), 1);
}

#[test]
fn a_mixed_uninstall_counts_a_manual_removal_as_success_and_a_failure_as_failure() {
    let fake = opencode_rig(&[("opencode.jsonc", "has")])
        .tool("vibe", "/c/vibe")
        .tool("codex", "/c/codex")
        .file(CONFIG, "x");
    fake.scripted.borrow_mut().extend([
        out(0, REMOVED),
        out(0, "No MCP server named 'harflow' found.\n"),
    ]);
    let selected = [ClientId::Vibe, ClientId::Opencode, ClientId::Codex];
    let report = uninstall(&fake, &ask(&selected, &[], false));
    let statuses: Vec<Status> = report.results.iter().map(|row| row.status).collect();
    assert_eq!(
        statuses,
        [Status::Removed, Status::Skipped, Status::NotInstalled]
    );
    assert_eq!(uninstall_exit_code(&report.results), 0);
    assert_eq!(argv_log(&fake), [REMOVE, "codex mcp remove harflow"]);
    let fake = opencode_rig(&[("opencode.jsonc", "has")])
        .tool("vibe", "/c/vibe")
        .tool("codex", "/c/codex")
        .file(CONFIG, "x");
    fake.scripted
        .borrow_mut()
        .extend([out(2, "bad\n"), out(3, "worse\n")]);
    let report = uninstall(&fake, &ask(&selected, &[], false));
    let statuses: Vec<Status> = report.results.iter().map(|row| row.status).collect();
    assert_eq!(statuses, [Status::Failed, Status::Skipped, Status::Failed]);
    assert_eq!(uninstall_exit_code(&report.results), 1);
    assert_eq!(
        fake.copies.borrow().len(),
        1,
        "the backup stays after a failed remove"
    );
}
