//! The CLI clients' rows over every way a command can end, including the untrusted ones.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use hf_domain::setup::{
    cli_client::{CliKind, Observed, claude_says_already_exists},
    cli_result::{Replacement, after_readd, after_remove, judge_add, preview},
    outcome::{ClientResult, Status},
};

const RESTORE: &str = "claude mcp add harflow -s user -e PATH=/p -- /s";

fn exit(code: i32, output: &str) -> Observed {
    Observed::Exit {
        code: Some(code),
        output: output.to_owned(),
    }
}

fn untrusted() -> Observed {
    Observed::Untrusted("the command's output did not finish".to_owned())
}

fn steps(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("step{i}")).collect()
}

fn shape(row: &ClientResult) -> (Status, &str) {
    (row.status, row.detail.as_str())
}

#[test]
fn argv_follows_each_clients_flag_order() {
    let join = |kind: CliKind| kind.add_argv("/s", "/p").join(" ");
    assert_eq!(
        join(CliKind::ClaudeCode),
        "claude mcp add harflow -s user -e PATH=/p -- /s"
    );
    assert_eq!(
        join(CliKind::Codex),
        "codex mcp add harflow --env PATH=/p -- /s"
    );
    assert_eq!(
        join(CliKind::Antigravity),
        "agy mcp add --env PATH=/p harflow -- /s"
    );
    assert_eq!(
        CliKind::ClaudeCode.remove_argv().join(" "),
        "claude mcp remove harflow -s user"
    );
    assert_eq!(
        CliKind::Codex.remove_argv().join(" "),
        "codex mcp remove harflow"
    );
    assert_eq!(
        CliKind::Antigravity.remove_argv().join(" "),
        "agy mcp remove harflow"
    );
}

#[test]
fn preview_names_the_command_and_never_fails() {
    let argv = CliKind::Codex.add_argv("/a b", "/p");
    let row = preview(CliKind::Codex, &argv);
    assert_eq!(row.status, Status::Previewed);
    assert_eq!(
        row.detail,
        "would run: codex mcp add harflow --env PATH=/p -- '/a b'"
    );
    assert_eq!(row.steps.len(), 1);
}

#[test]
fn the_shared_judge_follows_the_exit_and_the_timeout() {
    let kind = CliKind::Codex;
    let ok = judge_add(kind, steps(1), &exit(0, "anything"));
    assert_eq!(
        shape(&ok),
        (
            Status::Applied,
            "add command succeeded (~/.codex/config.toml)"
        )
    );
    let late = judge_add(kind, steps(1), &Observed::TimedOut);
    assert_eq!(
        shape(&late),
        (
            Status::Unknown,
            "timed out after 60s; the config may have changed"
        )
    );
    let bad = judge_add(kind, steps(1), &exit(3, "  boom \n"));
    assert_eq!(shape(&bad), (Status::Failed, "add command failed (exit 3)"));
    assert_eq!(bad.diagnostics, ["boom"]);
    let silent = judge_add(kind, steps(1), &exit(-9, ""));
    assert_eq!(silent.detail, "add command failed (exit -9)");
    assert!(silent.diagnostics.is_empty());
    let never = Observed::Exit {
        code: None,
        output: "could not run codex: x".into(),
    };
    let row = judge_add(kind, steps(1), &never);
    assert_eq!(
        shape(&row),
        (Status::Failed, "add command failed (exit None)")
    );
    assert_eq!(row.diagnostics, ["could not run codex: x"]);
}

#[test]
fn an_untrusted_add_is_unknown_even_with_exit_zero_and_success_text() {
    for kind in [CliKind::ClaudeCode, CliKind::Codex, CliKind::Antigravity] {
        let row = judge_add(kind, steps(1), &untrusted());
        assert_eq!(row.status, Status::Unknown);
        assert!(
            row.detail.contains("could not be confirmed"),
            "{}",
            row.detail
        );
        assert_eq!(row.diagnostics, ["the command's output did not finish"]);
    }
}

#[test]
fn claude_matches_the_collision_only_on_exit_one_and_ignores_case() {
    let text = "Error: MCP SERVER harflow ALREADY EXISTS IN user config";
    assert!(claude_says_already_exists(&exit(1, text)));
    assert!(!claude_says_already_exists(&exit(2, text)));
    assert!(!claude_says_already_exists(&exit(0, text)));
    assert!(!claude_says_already_exists(&exit(
        1,
        "mcp server not-harflow already exists in"
    )));
    assert!(!claude_says_already_exists(&Observed::TimedOut));
    assert!(!claude_says_already_exists(&Observed::Untrusted(
        text.to_owned()
    )));
}

fn stopped(replacement: Replacement) -> ClientResult {
    match replacement {
        Replacement::Stop(row) => row,
        Replacement::Proceed { .. } => panic!("expected a stop"),
    }
}

#[test]
fn the_replacement_removal_decides_whether_to_add_again() {
    let proceed = |observed: &Observed| match after_remove(steps(2), RESTORE, observed) {
        Replacement::Proceed { removed } => Some(removed),
        Replacement::Stop(_) => None,
    };
    assert_eq!(proceed(&exit(0, "")), Some(true));
    assert_eq!(
        proceed(&exit(1, "No MCP server named \"harflow\" in user scope")),
        Some(false)
    );
    assert_eq!(proceed(&exit(1, "other")), None);
    let timed = stopped(after_remove(steps(2), RESTORE, &Observed::TimedOut));
    assert_eq!(
        shape(&timed),
        (
            Status::Unknown,
            "an entry already existed; removing it timed out, so it may or may not still be there"
        )
    );
    assert_eq!(
        timed.diagnostics,
        [format!("if it is gone, restore it with: {RESTORE}")]
    );
    let failed = stopped(after_remove(steps(2), RESTORE, &exit(5, "no\n")));
    assert_eq!(
        failed.detail,
        "an entry already existed and could not be removed (exit 5); no replacement was attempted"
    );
    assert_eq!(
        (failed.status, failed.diagnostics.as_slice()),
        (Status::Failed, ["no".to_owned()].as_slice())
    );
}

#[test]
fn an_untrusted_replacement_removal_stops_even_when_it_reports_absence_or_success() {
    for text in [
        "",
        "No MCP server named \"harflow\" in user scope",
        "Removed MCP server harflow",
    ] {
        let row = stopped(after_remove(
            steps(2),
            RESTORE,
            &Observed::Untrusted(text.to_owned()),
        ));
        assert_eq!(row.status, Status::Unknown);
        assert_eq!(
            row.detail,
            "an entry already existed; removing it could not be confirmed, so it may or may not still be there"
        );
        assert_eq!(
            row.diagnostics[0],
            format!("if it is gone, restore it with: {RESTORE}")
        );
        assert_eq!(row.diagnostics[1], text);
        assert_eq!(row.steps.len(), 2);
    }
}

#[test]
fn the_second_add_rows_name_what_became_of_the_old_entry() {
    let ok = after_readd(steps(3), RESTORE, true, &exit(0, ""));
    assert_eq!(
        shape(&ok),
        (
            Status::Applied,
            "replaced the existing entry; add command succeeded (~/.claude.json, user scope)"
        )
    );
    let already = after_readd(steps(3), RESTORE, false, &exit(0, ""));
    assert_eq!(
        already.detail,
        "the reported entry was already gone; add command succeeded (~/.claude.json, user scope)"
    );
    let late = after_readd(steps(3), RESTORE, true, &Observed::TimedOut);
    assert_eq!(
        shape(&late),
        (
            Status::Unknown,
            "the previous entry was removed and the replacement timed out, so it may or may not have been written"
        )
    );
    assert_eq!(
        late.diagnostics,
        [format!("if nothing is registered, run: {RESTORE}")]
    );
    let bad = after_readd(steps(3), RESTORE, false, &exit(1, "again\n"));
    assert_eq!(
        shape(&bad),
        (
            Status::Failed,
            "the reported entry was already gone and the replacement failed (exit 1) \u{2014} assume harflow_mcp is NOT registered with Claude Code"
        )
    );
    assert_eq!(
        bad.diagnostics,
        [format!("restore it with: {RESTORE}"), "again".to_owned()]
    );
    assert_eq!(bad.steps.len(), 3);
}

#[test]
fn an_untrusted_second_add_is_unknown_with_the_restore_line() {
    let row = after_readd(steps(3), RESTORE, true, &Observed::Untrusted("why".into()));
    assert_eq!(
        shape(&row),
        (
            Status::Unknown,
            "the previous entry was removed and the replacement could not be confirmed, so it may or may not have been written"
        )
    );
    assert_eq!(
        row.diagnostics,
        [
            format!("if nothing is registered, run: {RESTORE}"),
            "why".to_owned()
        ]
    );
}
