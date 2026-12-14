//! Runner faults at every CLI step: a command whose end or output cannot be trusted is `unknown`
//! whatever its exit or text says, nothing destructive follows it, and its output is never read
//! for confirmations. Each fault class is applied to outcomes that would match on a trusted run
//! (the collision at exit 1, absence at the exit each client uses, success text at exit 0), so the
//! guard in front of every destructive transition is exercised directly. Cursor keeps its own
//! reading of the same faults (`tests_install_cursor`).
use super::{
    port::RunOutcome,
    tests_cli_install::{argv_log, install_row, out, remove_row, rig},
};
use hf_domain::setup::{client::ClientId, outcome::Status};

const COLLISION: &str = "MCP server harflow already exists in user config\n";
const ABSENT: &str = "No MCP server named \"harflow\" in user scope\n";
const CODEX_ABSENT: &str = "No MCP server named 'harflow' found.\n";
const AGY_ABSENT: &str = "Error: MCP server \"harflow\" not found\n";
const CLIENTS: [ClientId; 3] = [ClientId::ClaudeCode, ClientId::Codex, ClientId::Antigravity];

pub(super) type Fault = (&'static str, fn(RunOutcome) -> RunOutcome);

/// Each fault class and the text it reports, applied on top of any outcome.
pub(super) fn classes() -> Vec<Fault> {
    vec![
        ("the command could not be cleaned up: boom", |o| {
            RunOutcome {
                cleanup_error: Some("boom".into()),
                ..o
            }
        }),
        ("the command's output could not be read: eio", |o| {
            RunOutcome {
                capture_error: Some("eio".into()),
                ..o
            }
        }),
        ("the command's output did not finish", |o| RunOutcome {
            capture_incomplete: true,
            ..o
        }),
        ("the command printed more than 1 MiB of output", |o| {
            RunOutcome {
                overflow: true,
                ..o
            }
        }),
        ("the command could not be cleaned up: late", |o| {
            RunOutcome {
                timed_out: true,
                cleanup_error: Some("late".into()),
                ..o
            }
        }),
    ]
}

/// The trusted outcomes of an add that would send a client down each branch.
fn add_bases() -> Vec<RunOutcome> {
    vec![out(0, "Added\n"), out(1, COLLISION), out(0, COLLISION)]
}

/// The trusted outcomes of a remove that would be read as removed or as absent, per client.
fn remove_bases(client: ClientId) -> Vec<RunOutcome> {
    match client {
        ClientId::ClaudeCode => vec![out(0, ""), out(1, ABSENT), out(0, ABSENT)],
        ClientId::Codex => vec![
            out(0, "Removed global MCP server 'harflow'.\n"),
            out(0, CODEX_ABSENT),
            out(1, CODEX_ABSENT),
        ],
        _ => vec![
            out(0, "Removed MCP server \"harflow\"\n"),
            out(1, AGY_ABSENT),
            out(0, AGY_ABSENT),
        ],
    }
}

#[test]
fn an_untrusted_add_is_unknown_and_never_starts_a_replacement() {
    for client in CLIENTS {
        for base in add_bases() {
            for (why, fault) in classes() {
                let fake = rig(client, vec![fault(base.clone()), out(0, ""), out(0, "")]);
                let row = install_row(&fake, client, false);
                assert_eq!(row.status, Status::Unknown, "{client:?} {why}");
                assert!(row.detail.contains("could not be confirmed"));
                assert_eq!(row.diagnostics, [why]);
                assert_eq!(fake.runs.borrow().len(), 1, "{client:?} {why}: no step");
            }
        }
    }
}

#[test]
fn an_untrusted_replacement_removal_stops_before_the_second_add() {
    for base in remove_bases(ClientId::ClaudeCode) {
        for (why, fault) in classes() {
            let replies = vec![out(1, COLLISION), fault(base.clone()), out(0, "")];
            let fake = rig(ClientId::ClaudeCode, replies);
            let row = install_row(&fake, ClientId::ClaudeCode, false);
            assert_eq!(row.status, Status::Unknown, "{why}");
            assert_eq!(
                row.detail,
                "an entry already existed; removing it could not be confirmed, so it may or may not still be there"
            );
            assert_eq!(row.steps.len(), 2);
            assert!(
                row.diagnostics[0].starts_with("if it is gone, restore it with: claude mcp add")
            );
            assert_eq!(row.diagnostics.last().map(String::as_str), Some(why));
            assert_eq!(fake.runs.borrow().len(), 2, "{why}");
        }
    }
}

#[test]
fn an_untrusted_second_add_is_unknown_with_the_restore_command() {
    for base in add_bases() {
        for (why, fault) in classes() {
            let replies = vec![out(1, COLLISION), out(0, ""), fault(base.clone())];
            let fake = rig(ClientId::ClaudeCode, replies);
            let row = install_row(&fake, ClientId::ClaudeCode, false);
            assert_eq!(row.status, Status::Unknown, "{why}");
            assert!(
                row.detail
                    .ends_with("could not be confirmed, so it may or may not have been written")
            );
            assert_eq!(row.steps.len(), 3);
            assert!(
                row.diagnostics[0].starts_with("if nothing is registered, run: claude mcp add")
            );
            assert_eq!(row.diagnostics.last().map(String::as_str), Some(why));
            assert_eq!(fake.runs.borrow().len(), 3);
        }
    }
}

#[test]
fn an_untrusted_removal_is_unknown_even_when_it_says_removed_or_not_found() {
    for client in CLIENTS {
        for base in remove_bases(client) {
            for (why, fault) in classes() {
                let fake = rig(client, vec![fault(base.clone())]);
                let row = remove_row(&fake, client);
                assert_eq!(row.status, Status::Unknown, "{client:?} {why}");
                assert!(row.detail.contains("could not be confirmed"));
                assert_eq!(row.diagnostics, [why]);
                assert_eq!(row.steps.len(), 1);
            }
        }
    }
}

fn launch() -> RunOutcome {
    RunOutcome {
        launch_error: Some("could not run claude: [Errno 2] No such file or directory".into()),
        ..RunOutcome::default()
    }
}

#[test]
fn a_launch_failure_during_the_replacement_reads_as_exit_none() {
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), launch(), out(0, "")],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Failed);
    assert_eq!(
        row.detail,
        "an entry already existed and could not be removed (exit None); no replacement was attempted"
    );
    assert_eq!(
        row.diagnostics,
        ["could not run claude: [Errno 2] No such file or directory"]
    );
    assert_eq!(
        fake.runs.borrow().len(),
        2,
        "no re-add after a failed removal"
    );
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(0, ""), launch()],
    );
    let row = install_row(&fake, ClientId::ClaudeCode, false);
    assert_eq!(row.status, Status::Failed);
    assert!(row.detail.contains(
        "the replacement failed (exit None) \u{2014} assume harflow_mcp is NOT registered"
    ));
    assert!(row.diagnostics[0].starts_with("restore it with: claude mcp add"));
    assert_eq!(row.diagnostics.len(), 2);
    assert_eq!(row.steps.len(), 3);
}

#[test]
fn a_timeout_alone_keeps_the_python_rows_at_each_step() {
    let late = || RunOutcome {
        timed_out: true,
        ..RunOutcome::default()
    };
    let fake = rig(ClientId::Codex, vec![late()]);
    let row = install_row(&fake, ClientId::Codex, false);
    assert_eq!(
        row.detail,
        "timed out after 60s; the config may have changed"
    );
    let fake = rig(ClientId::ClaudeCode, vec![out(1, COLLISION), late()]);
    assert_eq!(
        install_row(&fake, ClientId::ClaudeCode, false).detail,
        "an entry already existed; removing it timed out, so it may or may not still be there"
    );
    let fake = rig(
        ClientId::ClaudeCode,
        vec![out(1, COLLISION), out(0, ""), late()],
    );
    assert_eq!(
        install_row(&fake, ClientId::ClaudeCode, false).detail,
        "the previous entry was removed and the replacement timed out, so it may or may not have been written"
    );
    for client in CLIENTS {
        let fake = rig(client, vec![late()]);
        let row = remove_row(&fake, client);
        assert_eq!(
            row.detail,
            "timed out after 60s; the entry may or may not still be there"
        );
        assert_eq!(argv_log(&fake).len(), 1);
    }
}
