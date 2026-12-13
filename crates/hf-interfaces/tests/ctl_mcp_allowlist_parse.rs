#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Argument handling of `harflow-ctl mcp-allowlist`: argparse's messages and their order.
use hf_domain::mcp_allowlist::backend::Backend;
use hf_interfaces::ctl::cli::{EditArgs, McpAllowlistArgs, Parsed, parse_ctl};

fn parse(tokens: &[&str]) -> Result<Parsed, (String, String)> {
    let mut argv = vec!["mcp-allowlist".to_owned()];
    argv.extend(tokens.iter().map(|t| (*t).to_owned()));
    parse_ctl(&argv, false).map_err(|e| (e.program, e.message))
}

fn failure(tokens: &[&str]) -> String {
    let (program, message) = parse(tokens).unwrap_err();
    format!("{program}: {message}")
}

const CHOICES: &str = "'claude', 'codex', 'opencode', 'vibe', 'antigravity', 'cursor'";

#[test]
fn reads_and_edits_parse() {
    let read = Parsed::McpAllowlist(McpAllowlistArgs {
        json: true,
        backend: Backend::Codex,
        edit: None,
    });
    assert_eq!(parse(&["--backend=codex", "--json"]).unwrap(), read);
    let edit = |remove, entry: &str| {
        Parsed::McpAllowlist(McpAllowlistArgs {
            json: false,
            backend: Backend::Cursor,
            edit: Some(EditArgs {
                remove,
                entry: entry.to_owned(),
            }),
        })
    };
    assert_eq!(
        parse(&["--backend", "cursor", "--allow", "a/b"]).unwrap(),
        edit(false, "a/b")
    );
    assert_eq!(
        parse(&["--backend", "cursor", "--remove=a/b"]).unwrap(),
        edit(true, "a/b")
    );
    assert_eq!(
        parse(&["--backend", "cursor", "--allow="]).unwrap(),
        edit(false, "")
    );
    assert_eq!(
        parse(&["--backend", "cursor", "--allow", "-1"]).unwrap(),
        edit(false, "-1")
    );
    assert_eq!(
        parse(&["--backend", "cursor", "--allow", "x/y", "--allow", "a/b"]).unwrap(),
        edit(false, "a/b")
    );
}

#[test]
fn usage_errors_use_argparse_wording_and_programs() {
    let sub = "harflow-ctl mcp-allowlist";
    assert_eq!(
        failure(&[]),
        format!("{sub}: the following arguments are required: --backend")
    );
    assert_eq!(
        failure(&["--json"]),
        format!("{sub}: the following arguments are required: --backend")
    );
    assert_eq!(
        failure(&["extra"]),
        format!("{sub}: the following arguments are required: --backend")
    );
    assert_eq!(
        failure(&["--backend", "nope"]),
        format!("{sub}: argument --backend: invalid choice: 'nope' (choose from {CHOICES})")
    );
    assert_eq!(
        failure(&["--backend", "it's"]),
        format!("{sub}: argument --backend: invalid choice: \"it's\" (choose from {CHOICES})")
    );
    assert_eq!(
        failure(&["--backend", "codex", "--allow", "a/b", "--remove", "a/b"]),
        format!("{sub}: argument --remove: not allowed with argument --allow")
    );
    assert_eq!(
        failure(&["--backend", "codex", "--remove", "b", "--allow", "a"]),
        format!("{sub}: argument --allow: not allowed with argument --remove")
    );
    for flag in ["--backend", "--allow", "--remove"] {
        assert_eq!(
            failure(&["--backend", "codex", flag]),
            format!("{sub}: argument {flag}: expected one argument")
        );
    }
    assert_eq!(
        failure(&["--backend", "codex", "--allow", "-x"]),
        format!("{sub}: argument --allow: expected one argument")
    );
    assert_eq!(
        failure(&["--backend", "codex", "extra"]),
        "harflow-ctl: unrecognized arguments: extra"
    );
    assert_eq!(
        failure(&["--backend", "codex", "--bogus"]),
        "harflow-ctl: unrecognized arguments: --bogus"
    );
}

#[test]
fn option_errors_come_in_token_order_before_the_missing_backend() {
    let sub = "harflow-ctl mcp-allowlist";
    assert_eq!(
        failure(&["--allow", "a/b", "--remove", "c/d", "--backend", "nope"]),
        format!("{sub}: argument --remove: not allowed with argument --allow")
    );
    assert_eq!(
        failure(&["--backend", "nope", "--allow", "a/b", "--remove", "c/d"]),
        format!("{sub}: argument --backend: invalid choice: 'nope' (choose from {CHOICES})")
    );
    assert_eq!(
        failure(&["--allow", "a/b", "--remove", "c/d"]),
        format!("{sub}: argument --remove: not allowed with argument --allow")
    );
}

#[test]
fn help_wins_unless_an_earlier_option_already_failed() {
    assert_eq!(parse(&["-h"]).unwrap(), Parsed::Help(Some("mcp-allowlist")));
    assert_eq!(
        parse(&["-h", "--backend", "nope"]).unwrap(),
        Parsed::Help(Some("mcp-allowlist"))
    );
    assert_eq!(
        parse(&["--backend", "codex", "--help"]).unwrap(),
        Parsed::Help(Some("mcp-allowlist"))
    );
    assert!(failure(&["--backend", "nope", "-h"]).contains("invalid choice: 'nope'"));
}

#[test]
fn the_command_is_offered_with_and_without_store_reads() {
    for reads in [false, true] {
        let message = parse_ctl(&["nope".to_owned()], reads).unwrap_err().message;
        assert!(
            message.contains("'version-info', 'state-inspect', 'mcp-allowlist'"),
            "{message}"
        );
    }
}
