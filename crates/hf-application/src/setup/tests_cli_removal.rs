//! Uninstall rows of the CLI clients: each client's matchers and exit gates, and untrusted runs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use hf_domain::setup::{
    cli_client::{CliKind, Observed},
    cli_result::remove_row,
    outcome::Status,
};

fn exit(code: i32, output: &str) -> Observed {
    Observed::Exit {
        code: Some(code),
        output: output.to_owned(),
    }
}

fn steps(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("step{i}")).collect()
}

fn removal(kind: CliKind, observed: &Observed) -> (Status, String, Vec<String>) {
    let row = remove_row(kind, steps(1), observed);
    (row.status, row.detail, row.diagnostics)
}

#[test]
fn claude_removal_rows() {
    let kind = CliKind::ClaudeCode;
    let absent = "No MCP server named \"harflow\" in user scope";
    assert_eq!(
        removal(kind, &exit(0, "")).1,
        "remove command succeeded (~/.claude.json, user scope)"
    );
    assert_eq!(removal(kind, &exit(1, absent)).0, Status::NotInstalled);
    assert_eq!(
        removal(kind, &exit(1, absent)).1,
        "nothing registered at user scope"
    );
    assert_eq!(removal(kind, &exit(2, absent)).0, Status::Failed);
    assert_eq!(
        removal(kind, &exit(1, "No MCP server named \"harflow2\"")).0,
        Status::Failed
    );
    assert_eq!(
        removal(kind, &Observed::TimedOut).1,
        "timed out after 60s; the entry may or may not still be there"
    );
    let failed = removal(kind, &exit(1, "bad"));
    assert_eq!(
        (failed.0, failed.1.as_str()),
        (Status::Failed, "remove command failed (exit 1)")
    );
    assert_eq!(failed.2, ["bad"]);
}

#[test]
fn codex_removal_rows_use_whole_lines_on_exit_zero() {
    let kind = CliKind::Codex;
    let removed = "Removed global MCP server 'harflow'.";
    let absent = "No MCP server named 'harflow' found.";
    assert_eq!(
        removal(kind, &exit(0, &format!("  {removed}  \n"))).0,
        Status::Removed
    );
    assert_eq!(
        removal(kind, &exit(0, &format!("x\n{absent}"))).0,
        Status::NotInstalled
    );
    assert_eq!(
        removal(kind, &exit(0, &format!("x {removed}"))).0,
        Status::Unknown
    );
    assert_eq!(
        removal(kind, &exit(0, "Removed global MCP server 'harflow2'.")).0,
        Status::Unknown
    );
    assert_eq!(
        removal(kind, &exit(0, "Removed global MCP server 'harflow'")).0,
        Status::Unknown
    );
    assert_eq!(removal(kind, &exit(1, removed)).0, Status::Failed);
    assert_eq!(
        removal(kind, &exit(0, &format!("{removed}\u{2028}{absent}"))).0,
        Status::Removed
    );
    assert_eq!(
        removal(kind, &exit(0, &format!("{absent}\u{b}{removed}"))).0,
        Status::Removed
    );
    let both = removal(kind, &exit(0, &format!("{absent}\n{removed}")));
    assert_eq!(both.0, Status::Removed, "removed is checked first");
    let odd = removal(kind, &exit(0, "hello"));
    assert_eq!(
        odd.1,
        "remove exited 0 but did not report a recognised outcome; the entry may or may not still be there"
    );
    assert_eq!(odd.2, ["hello"]);
    assert_eq!(removal(kind, &Observed::TimedOut).0, Status::Unknown);
}

#[test]
fn antigravity_removal_rows() {
    let kind = CliKind::Antigravity;
    assert_eq!(
        removal(kind, &exit(0, "Removed MCP server \"harflow\"")).0,
        Status::Removed
    );
    assert_eq!(
        removal(kind, &exit(0, "Removed MCP server harflow")).0,
        Status::Unknown
    );
    assert_eq!(
        removal(kind, &exit(0, "Error: MCP server \"harflow\" not found")).0,
        Status::Unknown
    );
    assert_eq!(
        removal(kind, &exit(1, "Error: MCP server \"harflow\" not found\n")).0,
        Status::NotInstalled
    );
    assert_eq!(
        removal(kind, &exit(2, "Error: MCP server \"harflow\" not found")).0,
        Status::Failed
    );
    assert_eq!(
        removal(kind, &exit(1, "Error: MCP server \"x-harflow\" not found")).0,
        Status::Failed
    );
    assert_eq!(
        removal(kind, &exit(1, "boom")).1,
        "remove command failed (exit 1)"
    );
}

#[test]
fn an_untrusted_removal_is_unknown_whatever_it_says() {
    let says = [
        "Removed MCP server \"harflow\"",
        "Removed global MCP server 'harflow'.",
        "No MCP server named \"harflow\" in user scope",
        "No MCP server named 'harflow' found.",
    ];
    for kind in [CliKind::ClaudeCode, CliKind::Codex, CliKind::Antigravity] {
        for text in says {
            let row = remove_row(kind, steps(1), &Observed::Untrusted(text.to_owned()));
            assert_eq!(row.status, Status::Unknown);
            assert!(row.detail.contains("could not be confirmed"));
            assert_eq!(row.diagnostics, [text]);
        }
    }
}
