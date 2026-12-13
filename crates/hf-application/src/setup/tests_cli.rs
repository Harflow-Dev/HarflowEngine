//! The probes that run a client's own CLI: codex's listing and cursor's version line.
use super::{
    port::RunOutcome,
    tests::{Fake, rows},
};
use hf_domain::setup::client::ClientId;

#[test]
fn codex_run_failures_map_to_error_rows() {
    let base = || Fake::new().tool("codex", "/bin/codex");
    let report = |outcome: RunOutcome| {
        let mut fake = base();
        fake.run = outcome;
        rows(&fake, &[ClientId::Codex])
            .inspections
            .remove(0)
            .error
            .unwrap_or_default()
    };
    assert_eq!(
        report(RunOutcome {
            timed_out: true,
            ..RunOutcome::default()
        }),
        "`codex mcp list --json` timed out"
    );
    assert_eq!(
        report(RunOutcome {
            overflow: true,
            exit: Some(0),
            ..RunOutcome::default()
        }),
        "`codex mcp list --json` printed more than 1 MiB of output"
    );
    assert_eq!(
        report(RunOutcome {
            exit: Some(2),
            stdout: b"a\n".to_vec(),
            stderr: b"b\n".to_vec(),
            ..RunOutcome::default()
        }),
        "`codex mcp list --json` failed (exit 2): a\nb"
    );
    assert_eq!(
        report(RunOutcome {
            exit: None,
            ..RunOutcome::default()
        }),
        "`codex mcp list --json` failed (exit None): "
    );
    assert_eq!(
        report(RunOutcome {
            launch_error: Some("could not run codex: x".into()),
            ..RunOutcome::default()
        }),
        "`codex mcp list --json` failed (exit None): could not run codex: x"
    );
    assert!(
        report(RunOutcome {
            exit: Some(0),
            stdout: b"{}".to_vec(),
            ..RunOutcome::default()
        })
        .ends_with("did not print a JSON array")
    );
}

#[test]
fn codex_runs_from_home_with_stdin_closed_and_a_sixty_second_budget() {
    let mut fake = Fake::new().tool("codex", "/bin/codex");
    fake.run = RunOutcome {
        exit: Some(0),
        stdout: b"[]".to_vec(),
        ..RunOutcome::default()
    };
    rows(&fake, &[ClientId::Codex]);
    let request = fake.runs.borrow()[0].clone();
    assert_eq!(request.argv, ["codex", "mcp", "list", "--json"]);
    assert_eq!(
        (
            request.cwd.as_deref(),
            request.stdin_null,
            request.timeout_seconds
        ),
        (Some("/h"), true, 60)
    );
}

#[test]
fn undecodable_codex_output_is_an_inspection_fault_even_when_it_exits_zero() {
    let mut fake = Fake::new().tool("codex", "/bin/codex");
    fake.run = RunOutcome {
        exit: Some(0),
        stdout: vec![b'[', 0xff],
        ..RunOutcome::default()
    };
    let row = &rows(&fake, &[ClientId::Codex]).inspections[0];
    assert!(row.available);
    assert_eq!(
        row.error.as_deref(),
        Some("'utf-8' codec can't decode byte 0xff in position 1: invalid start byte")
    );
}

#[test]
fn cursor_probes_cursor_agent_then_agent_and_accepts_only_a_version_line() {
    let mut fake = Fake::new()
        .tool("cursor-agent", "/b/cursor-agent")
        .tool("agent", "/b/agent");
    fake.run = RunOutcome {
        exit: Some(0),
        stdout: b"2026.10.22-ab12\n".to_vec(),
        ..RunOutcome::default()
    };
    let row = &rows(&fake, &[ClientId::Cursor]).inspections[0];
    assert!(row.available);
    assert_eq!(fake.runs.borrow().len(), 1);
    let request = fake.runs.borrow()[0].clone();
    assert_eq!(
        (
            request.argv,
            request.cwd,
            request.stdin_null,
            request.timeout_seconds
        ),
        (
            vec!["/b/cursor-agent".to_owned(), "--version".to_owned()],
            None,
            false,
            15
        )
    );
    fake.run = RunOutcome {
        exit: Some(0),
        stdout: b"v1\n".to_vec(),
        ..RunOutcome::default()
    };
    fake.runs.borrow_mut().clear();
    let row = &rows(&fake, &[ClientId::Cursor]).inspections[0];
    assert!(!row.available);
    assert_eq!(fake.runs.borrow().len(), 2);
}

#[test]
fn cursor_undecodable_version_output_is_an_errored_availability() {
    let mut fake = Fake::new().tool("agent", "/b/agent");
    fake.run = RunOutcome {
        exit: Some(0),
        stdout: vec![0xff],
        ..RunOutcome::default()
    };
    let row = &rows(&fake, &[ClientId::Cursor]).inspections[0];
    assert_eq!((row.available, row.installed), (false, None));
    assert!(
        row.error
            .as_deref()
            .is_some_and(|text| text.contains("0xff"))
    );
    assert!(row.notes.is_empty());
}

#[test]
fn cursor_cleanup_or_capture_trouble_beside_a_valid_version_is_an_errored_availability() {
    let outcomes = [
        RunOutcome {
            cleanup_error: Some("could not kill the process group: x".into()),
            ..ok_version()
        },
        RunOutcome {
            capture_error: Some("pipe broke".into()),
            ..ok_version()
        },
        RunOutcome {
            capture_incomplete: true,
            ..ok_version()
        },
    ];
    for outcome in outcomes {
        let mut fake = Fake::new().tool("cursor-agent", "/b/cursor-agent");
        fake.run = outcome;
        let row = &rows(&fake, &[ClientId::Cursor]).inspections[0];
        assert!(!row.available && row.installed.is_none(), "{row:?}");
        assert!(row.error.is_some() && row.notes.is_empty(), "{row:?}");
    }
}

fn ok_version() -> RunOutcome {
    RunOutcome {
        exit: Some(0),
        stdout: b"2026.10.22-ab12\n".to_vec(),
        ..RunOutcome::default()
    }
}

#[test]
fn codex_capture_trouble_is_a_row_error_and_never_parsed() {
    let base = RunOutcome {
        exit: Some(0),
        stdout: b"[]".to_vec(),
        ..RunOutcome::default()
    };
    let cases = [
        (
            RunOutcome {
                capture_incomplete: true,
                ..base.clone()
            },
            "`codex mcp list --json` output did not finish",
        ),
        (
            RunOutcome {
                capture_error: Some("pipe broke".into()),
                ..base.clone()
            },
            "`codex mcp list --json` output could not be read: pipe broke",
        ),
        (
            RunOutcome {
                cleanup_error: Some("could not reap the process: x".into()),
                ..base
            },
            "`codex mcp list --json` could not be cleaned up: could not reap the process: x",
        ),
    ];
    for (outcome, want) in cases {
        let mut fake = Fake::new().tool("codex", "/bin/codex");
        fake.run = outcome;
        let row = &rows(&fake, &[ClientId::Codex]).inspections[0];
        assert_eq!((row.installed, row.error.as_deref()), (None, Some(want)));
    }
}

#[test]
fn a_timeout_with_a_failed_cleanup_says_both() {
    let mut fake = Fake::new().tool("codex", "/bin/codex");
    fake.run = RunOutcome {
        timed_out: true,
        cleanup_error: Some("could not kill the process group: x".into()),
        ..RunOutcome::default()
    };
    let row = &rows(&fake, &[ClientId::Codex]).inspections[0];
    assert_eq!(
        row.error.as_deref(),
        Some(
            "`codex mcp list --json` timed out (cleanup failed: could not kill the process group: x)"
        )
    );
}
