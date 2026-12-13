//! Uninstall and mixed runs for Claude Code, Codex and Antigravity over scripted commands.
use super::{
    install::{install, uninstall},
    tests::Fake,
    tests_cli_install::{argv_log, out, remove_row},
    tests_install::{ask, with_server},
};
use hf_domain::setup::{client::ClientId, outcome::Status};

#[test]
fn uninstall_runs_each_clients_remove_command_without_a_server() {
    let cases = [
        (
            ClientId::ClaudeCode,
            "claude mcp remove harflow -s user",
            out(0, ""),
        ),
        (
            ClientId::Codex,
            "codex mcp remove harflow",
            out(0, "Removed global MCP server 'harflow'.\n"),
        ),
        (
            ClientId::Antigravity,
            "agy mcp remove harflow",
            out(0, "Removed MCP server \"harflow\"\n"),
        ),
    ];
    for (client, line, reply) in cases {
        let fake = Fake::new().tool(line.split(' ').next().unwrap(), "/c/x");
        fake.scripted.borrow_mut().push_back(reply);
        let row = remove_row(&fake, client);
        assert_eq!(row.status, Status::Removed, "{line}");
        assert_eq!(row.steps, [line]);
        assert_eq!(argv_log(&fake), [line]);
        assert_eq!(fake.runs.borrow()[0].cwd.as_deref(), Some("/h"));
    }
}

#[test]
fn an_absent_cli_is_skipped_or_failed_when_named_on_uninstall_and_install() {
    let fake = Fake::new();
    let skipped = uninstall(&fake, &ask(&[ClientId::Codex], &[], false))
        .results
        .remove(0);
    assert_eq!(
        (skipped.status, skipped.detail.as_str()),
        (Status::Skipped, "`codex` is not on PATH")
    );
    let named = uninstall(&fake, &ask(&[ClientId::Codex], &[ClientId::Codex], false))
        .results
        .remove(0);
    assert_eq!(named.status, Status::Failed);
    let fake = with_server();
    let report = install(&fake, &ask(&[ClientId::Antigravity], &[], false)).unwrap();
    assert_eq!(report.results[0].status, Status::Skipped);
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn a_mixed_run_keeps_going_after_a_failure_and_keeps_earlier_changes() {
    let fake = with_server()
        .tool("claude", "/c/claude")
        .tool("codex", "/c/codex")
        .tool("agy", "/c/agy");
    fake.scripted
        .borrow_mut()
        .extend([out(0, ""), out(4, "no\n"), out(0, "")]);
    let selected = [ClientId::ClaudeCode, ClientId::Codex, ClientId::Antigravity];
    let report = install(&fake, &ask(&selected, &[], false)).unwrap();
    let statuses: Vec<Status> = report.results.iter().map(|row| row.status).collect();
    assert_eq!(statuses, [Status::Applied, Status::Failed, Status::Applied]);
    assert_eq!(fake.runs.borrow().len(), 3);
}
