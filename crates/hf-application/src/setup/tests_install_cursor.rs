//! Cursor's install steps: the re-probe of its binary, the file edit and `mcp enable`.
use super::{
    install::{install, uninstall},
    port::{FileRead, RunOutcome},
    tests::Fake,
    tests_install::{ask, object, run_install, with_server},
};
use hf_domain::{
    setup::{
        client::ClientId,
        outcome::{ClientResult, Status},
    },
    workflow::json::Json,
};

const CURSOR_FILE: &str = "/h/.cursor/mcp.json";
const NOT_FOUND: &str =
    "Cursor Agent CLI was not found (`cursor-agent` or `agent` with a Cursor version line)";

fn version() -> RunOutcome {
    RunOutcome {
        exit: Some(0),
        stdout: b"2026.10.22-27dcf5f\n".to_vec(),
        ..RunOutcome::default()
    }
}

fn fake(replies: Vec<RunOutcome>) -> Fake {
    let fake = with_server().tool("cursor-agent", "/c/cursor-agent");
    fake.scripted.borrow_mut().extend(replies);
    fake
}

fn cursor_row(fake: &Fake) -> ClientResult {
    run_install(fake, &[ClientId::Cursor], false)
        .results
        .remove(0)
}

#[test]
fn install_probes_twice_writes_then_enables_from_home_with_stdin_closed() {
    let fake = fake(vec![
        version(),
        version(),
        RunOutcome {
            exit: Some(0),
            ..RunOutcome::default()
        },
    ]);
    let row = cursor_row(&fake);
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Applied, "wrote /h/.cursor/mcp.json")
    );
    let runs = fake.runs.borrow();
    let argv: Vec<&[String]> = runs.iter().map(|run| run.argv.as_slice()).collect();
    assert_eq!(argv[0], ["/c/cursor-agent", "--version"]);
    assert_eq!(argv[1], ["/c/cursor-agent", "--version"]);
    assert_eq!(argv[2], ["/c/cursor-agent", "mcp", "enable", "harflow"]);
    assert_eq!(runs[2].cwd.as_deref(), Some("/h"));
    assert!(runs[2].stdin_null);
    assert_eq!(runs[2].timeout_seconds, 60);
    let writes = fake.writes.borrow();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, CURSOR_FILE);
    let body = String::from_utf8(writes[0].1.clone()).unwrap();
    assert!(
        body.contains("\"PATH\":\"/s:/c:/opt/homebrew/bin"),
        "{body}"
    );
}

#[test]
fn a_failed_enable_keeps_the_written_file_and_always_adds_the_tail() {
    for (outcome, tail) in [
        (
            RunOutcome {
                exit: Some(3),
                stdout: b"denied\n".to_vec(),
                stderr: b"more\n".to_vec(),
                ..RunOutcome::default()
            },
            "denied\nmore",
        ),
        (
            RunOutcome {
                exit: Some(1),
                ..RunOutcome::default()
            },
            "",
        ),
        (
            RunOutcome {
                timed_out: true,
                ..RunOutcome::default()
            },
            "",
        ),
        (
            RunOutcome {
                launch_error: Some("could not run /c/cursor-agent: x".into()),
                ..RunOutcome::default()
            },
            "could not run /c/cursor-agent: x",
        ),
        (
            RunOutcome {
                exit: Some(-9),
                ..RunOutcome::default()
            },
            "",
        ),
    ] {
        let fake = fake(vec![version(), version(), outcome]);
        let row = cursor_row(&fake);
        assert_eq!(row.status, Status::Failed);
        assert_eq!(
            row.detail,
            "wrote /h/.cursor/mcp.json, but enabling the server failed"
        );
        assert_eq!(row.diagnostics, [tail]);
        assert!(row.steps.is_empty());
        assert_eq!(fake.writes.borrow().len(), 1);
    }
}

#[test]
fn an_enable_run_that_cannot_be_trusted_is_a_failed_row_with_the_reason() {
    for (outcome, text) in [
        (
            RunOutcome {
                cleanup_error: Some("stuck".into()),
                exit: Some(0),
                ..RunOutcome::default()
            },
            "the command could not be cleaned up: stuck",
        ),
        (
            RunOutcome {
                capture_incomplete: true,
                exit: Some(0),
                ..RunOutcome::default()
            },
            "the command's output did not finish",
        ),
        (
            RunOutcome {
                capture_error: Some("eio".into()),
                exit: Some(0),
                ..RunOutcome::default()
            },
            "the command's output could not be read: eio",
        ),
        (
            RunOutcome {
                overflow: true,
                exit: Some(0),
                ..RunOutcome::default()
            },
            "the command printed more than 1 MiB of output",
        ),
    ] {
        let row = cursor_row(&fake(vec![version(), version(), outcome]));
        assert_eq!(
            (row.status, row.diagnostics),
            (Status::Failed, vec![text.to_owned()])
        );
    }
}

#[test]
fn output_that_is_not_utf8_fails_the_row_with_the_decode_error_after_the_write() {
    let outcome = RunOutcome {
        exit: Some(0),
        stdout: vec![0xff],
        ..RunOutcome::default()
    };
    let fake = fake(vec![version(), version(), outcome]);
    let row = cursor_row(&fake);
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.detail,
        "'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"
    );
    assert_eq!(fake.writes.borrow().len(), 1);
}

#[test]
fn a_long_tail_keeps_its_last_600_characters() {
    let long = "x".repeat(700).into_bytes();
    let outcome = RunOutcome {
        exit: Some(1),
        stdout: long,
        ..RunOutcome::default()
    };
    let row = cursor_row(&fake(vec![version(), version(), outcome]));
    assert_eq!(row.diagnostics[0].chars().count(), 601);
    assert!(row.diagnostics[0].starts_with('\u{2026}'));
}

#[test]
fn a_binary_that_stops_being_cursor_before_the_write_writes_nothing() {
    let not_cursor = RunOutcome {
        exit: Some(0),
        stdout: b"1.2.3\n".to_vec(),
        ..RunOutcome::default()
    };
    let fake = fake(vec![version(), not_cursor]);
    let row = cursor_row(&fake);
    assert_eq!(
        row.detail,
        "Cursor Agent CLI was not found; nothing was written"
    );
    assert!(fake.writes.borrow().is_empty());
}

#[test]
fn a_concurrent_change_has_no_diagnostic_for_cursor() {
    use std::collections::VecDeque;
    let text = super::tests::compact(&object(Vec::new()));
    let fake = fake(vec![version(), version()]).json_file(CURSOR_FILE, object(Vec::new()));
    fake.queued.borrow_mut().insert(
        CURSOR_FILE.into(),
        VecDeque::from([
            FileRead::Text(text.clone()),
            FileRead::Text(text),
            FileRead::Text("x".into()),
        ]),
    );
    let row = cursor_row(&fake);
    assert_eq!(row.status, Status::Failed);
    assert!(row.diagnostics.is_empty());
}

#[test]
fn a_missing_cursor_is_skipped_unless_named_and_a_probe_fault_always_fails() {
    let absent = with_server();
    let listed = [ClientId::Cursor];
    let skipped = run_install(&absent, &listed, false).results.remove(0);
    assert_eq!(
        (skipped.status, skipped.detail.as_str()),
        (Status::Skipped, NOT_FOUND)
    );
    let named = install(&absent, &ask(&listed, &listed, false)).unwrap();
    assert_eq!(named.results[0].status, Status::Failed);
    let faulty = fake(vec![RunOutcome {
        capture_error: Some("eio".into()),
        ..RunOutcome::default()
    }]);
    let row = run_install(&faulty, &listed, false).results.remove(0);
    assert_eq!((row.status, row.detail.as_str()), (Status::Failed, "eio"));
    assert!(faulty.writes.borrow().is_empty());
}

#[test]
fn a_dry_run_of_a_missing_cursor_previews_with_a_note_and_runs_nothing_else() {
    let absent = with_server();
    let row = run_install(&absent, &[ClientId::Cursor], true)
        .results
        .remove(0);
    assert_eq!(row.status, Status::Previewed);
    assert_eq!(row.detail, "would write /h/.cursor/mcp.json");
    assert_eq!(
        row.diagnostics.last().unwrap(),
        &format!("note: {NOT_FOUND}")
    );
    let available = fake(vec![version()]);
    let row = run_install(&available, &[ClientId::Cursor], true)
        .results
        .remove(0);
    assert!(!row.diagnostics.iter().any(|line| line.starts_with("note:")));
    assert_eq!(available.runs.borrow().len(), 1);
    assert!(available.writes.borrow().is_empty());
}

#[test]
fn uninstall_edits_the_file_and_never_runs_disable_or_reprobes() {
    let entry = object(vec![("harflow", Json::int(1)), ("other", Json::int(2))]);
    let fake = fake(vec![version()]).json_file(CURSOR_FILE, object(vec![("mcpServers", entry)]));
    let report = uninstall(&fake, &ask(&[ClientId::Cursor], &[], false));
    assert_eq!(report.results[0].status, Status::Removed);
    assert_eq!(fake.runs.borrow().len(), 1);
    let named = uninstall(
        &with_server(),
        &ask(&[ClientId::Cursor], &[ClientId::Cursor], false),
    );
    assert_eq!(
        (named.results[0].status, named.results[0].detail.as_str()),
        (Status::Failed, NOT_FOUND)
    );
}

#[test]
fn a_timeout_whose_cleanup_failed_reports_the_cleanup_uncertainty_first() {
    let outcome = RunOutcome {
        timed_out: true,
        cleanup_error: Some("stuck".into()),
        ..RunOutcome::default()
    };
    let row = cursor_row(&fake(vec![version(), version(), outcome]));
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.diagnostics,
        ["the command could not be cleaned up: stuck"]
    );
}
