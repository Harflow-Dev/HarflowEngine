//! Mistral Vibe's matchers and rows over every way a command can end. Each row of the matcher table
//! in the P28c2 receipt has a test here, and an oracle scenario in the corpus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use hf_domain::setup::{
    cli_client::{
        CliKind, Observed, vibe_says_added, vibe_says_already_configured, vibe_says_name_conflict,
        vibe_says_not_configured, vibe_says_removed,
    },
    outcome::{ClientResult, Status},
    vibe_result::{FirstAdd, first_add},
};

pub(super) const RESTORE: &str =
    "vibe mcp add harflow --transport stdio --command /s --env PATH=/p";
pub(super) const ADDED: &str = "Added MCP server `harflow`.";
pub(super) const ALREADY: &str = "MCP server `harflow` is already configured.";
pub(super) const REMOVED: &str = "Removed MCP server `harflow`.";
pub(super) const ABSENT: &str = "MCP server `harflow` is not configured in the user config.";
const CONFLICT: &str = "vibe mcp: error: MCP server name `harflow` is already configured.";

pub(super) fn exit(code: i32, output: &str) -> Observed {
    Observed::Exit {
        code: Some(code),
        output: output.to_owned(),
    }
}

fn untrusted() -> Observed {
    Observed::Untrusted("the command's output did not finish".to_owned())
}

pub(super) fn steps(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("step{i}")).collect()
}

pub(super) fn shape(row: &ClientResult) -> (Status, &str) {
    (row.status, row.detail.as_str())
}

type Matcher = fn(&Observed) -> bool;

#[test]
fn argv_puts_the_command_behind_a_flag_with_no_separator() {
    assert_eq!(
        CliKind::Vibe.add_argv("/s", "/p").join(" "),
        "vibe mcp add harflow --transport stdio --command /s --env PATH=/p"
    );
    assert_eq!(
        CliKind::Vibe.remove_argv().join(" "),
        "vibe mcp remove harflow"
    );
    assert_eq!(
        CliKind::Opencode.add_argv("/s", "/p").join(" "),
        "opencode mcp add harflow --env PATH=/p -- /s"
    );
}

/// The five matchers: the sentence, and whether the exit is gated (all but the name conflict).
#[test]
fn every_matcher_wants_a_whole_line_and_its_exit_gate() {
    let table: [(Matcher, &str, bool); 5] = [
        (vibe_says_added, ADDED, true),
        (vibe_says_already_configured, ALREADY, true),
        (vibe_says_removed, REMOVED, true),
        (vibe_says_not_configured, ABSENT, true),
        (vibe_says_name_conflict, CONFLICT, false),
    ];
    for (matcher, sentence, gated) in table {
        assert!(matcher(&exit(0, sentence)), "{sentence}");
        assert!(matcher(&exit(
            0,
            &format!("  {}  \n", sentence.to_uppercase())
        )));
        assert!(matcher(&exit(0, &format!("note\n{sentence}\nmore"))));
        assert!(matcher(&exit(0, &format!("a\r\n{sentence}\r\nb"))));
        assert!(matcher(&exit(0, &format!("a\u{b}{sentence}\u{c}b"))));
        assert!(!matcher(&exit(0, &format!("x {sentence}"))), "prefix");
        assert!(!matcher(&exit(0, &format!("{sentence} x"))), "suffix");
        assert!(!matcher(&exit(0, &sentence.replace("harflow", "harflow2"))));
        assert!(!matcher(&exit(0, &sentence.replace('`', "'"))), "backticks");
        assert!(!matcher(&exit(0, sentence.trim_end_matches('.'))), "period");
        assert!(!matcher(&exit(0, "")));
        assert_eq!(matcher(&exit(1, sentence)), !gated, "{sentence} at exit 1");
        assert_eq!(matcher(&exit(2, sentence)), !gated);
        assert!(!matcher(&untrusted()) && !matcher(&Observed::TimedOut));
    }
}

#[test]
fn a_sentence_split_across_streams_does_not_match_but_the_streams_are_joined_bare() {
    // Standard output then standard error, with no separator: the tail of one is glued to the
    // head of the other, so a whole line on stderr after unterminated stdout is not a line.
    assert!(!vibe_says_added(&exit(0, &format!("tail{ADDED}"))));
    assert!(vibe_says_added(&exit(0, &format!("tail\n{ADDED}"))));
}

#[test]
fn the_first_add_is_judged_by_exit_then_by_the_sentence() {
    let done = |observed: &Observed| match first_add(steps(1), observed) {
        FirstAdd::Done(row) => Some(row),
        FirstAdd::Replace => None,
    };
    let applied = done(&exit(0, &format!("{ADDED}\n"))).unwrap();
    assert_eq!(
        shape(&applied),
        (
            Status::Applied,
            "add command succeeded (~/.vibe/config.toml)"
        )
    );
    assert!(
        done(&exit(0, ALREADY)).is_none(),
        "identical entry replaces"
    );
    assert!(
        done(&exit(2, CONFLICT)).is_none(),
        "differing entry replaces"
    );
    assert!(done(&exit(1, CONFLICT)).is_none(), "any failing exit");
    assert!(
        done(&exit(0, &format!("{ALREADY}\n{ADDED}"))).is_some(),
        "added wins"
    );
    assert_eq!(
        done(&exit(0, &format!("{CONFLICT}\n"))).unwrap().status,
        Status::Unknown
    );
    let failed = done(&exit(2, "boom\n")).unwrap();
    assert_eq!(
        shape(&failed),
        (Status::Failed, "add command failed (exit 2)")
    );
    assert_eq!(failed.diagnostics, ["boom"]);
    assert!(done(&exit(2, ALREADY)).unwrap().status == Status::Failed);
    let silent = done(&exit(3, "")).unwrap();
    assert!(silent.diagnostics.is_empty());
    let unrecognised = done(&exit(0, "hello\n")).unwrap();
    assert_eq!(
        shape(&unrecognised),
        (
            Status::Unknown,
            "add exited 0 but did not report a recognised confirmation; the config may have changed"
        )
    );
    assert_eq!(unrecognised.diagnostics, ["hello"]);
    let launch = Observed::Exit {
        code: None,
        output: "could not run vibe: x".to_owned(),
    };
    assert_eq!(
        done(&launch).unwrap().detail,
        "add command failed (exit None)"
    );
    assert_eq!(
        done(&Observed::TimedOut).unwrap().detail,
        "timed out after 60s; the config may have changed"
    );
}

#[test]
fn an_untrusted_add_is_unknown_even_with_collision_or_success_text() {
    for text in [ADDED, ALREADY, CONFLICT] {
        let observed = Observed::Untrusted(format!("could not be read: {text}"));
        let FirstAdd::Done(row) = first_add(steps(1), &observed) else {
            panic!("an untrusted add must not start a replacement");
        };
        assert_eq!(row.status, Status::Unknown);
        assert!(row.detail.contains("could not be confirmed"));
        assert_eq!(row.diagnostics.len(), 1);
    }
}
