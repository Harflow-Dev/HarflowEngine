//! The exact-text matchers of `denials`, including the captured detail.
use super::denials::{is_refusal, match_text};

fn category(text: &str) -> Option<&'static str> {
    match_text(text).map(|(c, _)| c)
}

#[test]
fn deny_rule_captures_the_command() {
    let rows = [
        (
            "Permission to use Bash with command git push has been denied.",
            "git push",
        ),
        (
            "Permission to use mcp__srv__tool with command x has been denied.",
            "x",
        ),
        (
            "Permission to use Bash with command line1\nline2 has been denied.",
            "line1\nline2",
        ),
        (
            "Permission to use Bash with command \n has been denied.",
            "\n",
        ),
        // Greedy: the last closing phrase ends the command.
        (
            "Permission to use Bash with command echo has been denied. y has been denied.",
            "echo has been denied. y",
        ),
        (
            "Permission to use Bash with command a with command b has been denied.",
            "a with command b",
        ),
        (
            "Permission to use Bash with command é\u{a0}x has been denied.",
            "é\u{a0}x",
        ),
    ];
    for (text, command) in rows {
        assert_eq!(
            match_text(text),
            Some(("deny_rule", Some(command))),
            "{text:?}"
        );
    }
}
#[test]
fn deny_rule_near_misses() {
    let rows = [
        "Permission to use Bash with command git push has been denied",
        "Permission to use Bash with command git push has been denied.\n",
        "Permission to use Bash with command git push has been denied. ",
        " Permission to use Bash with command git push has been denied.",
        "permission to use Bash with command git push has been denied.",
        "Permission to use Bash with command  has been denied.",
        "Permission to use Bash with command has been denied.",
        "Permission to use  with command x has been denied.",
        "Permission to use with command x has been denied.",
        "Permission to use Bash\u{a0}with command x has been denied.",
        "Permission to use Bash  with command x has been denied.",
        "Permission to use Bash with commands x has been denied.",
        "Permission to use two words with command x has been denied.",
        "Permission to use Bash with command x has been denied!",
    ];
    for text in rows {
        assert_eq!(category(text), None, "{text:?}");
    }
}
#[test]
fn deny_rule_tool_token_stops_at_unicode_whitespace_only_when_followed_by_a_space() {
    // `\S+` ends at any whitespace, but the literal following space must be a plain space.
    assert_eq!(
        category("Permission to use A with command x has been denied."),
        Some("deny_rule")
    );
    assert_eq!(
        category("Permission to use A\u{2003}with command x has been denied."),
        None
    );
}
#[test]
fn approval_required_texts_are_exact() {
    for text in [
        "This command requires approval",
        "Claude requested permissions to use Bash, but you haven't granted it yet.",
    ] {
        assert_eq!(
            match_text(text),
            Some(("approval_required", None)),
            "{text}"
        );
    }
    for text in [
        "This command requires approval.",
        "this command requires approval",
        " This command requires approval",
        "This command requires approval\n",
        "Claude requested permissions to use Bash, but you haven't granted it yet",
        "Claude requested permissions to use Read, but you haven't granted it yet.",
    ] {
        assert_eq!(category(text), None, "{text:?}");
    }
}
#[test]
fn chained_command_captures_the_part() {
    let prefix =
        "This Bash command contains multiple operations. The following part requires approval: ";
    let rows = [
        "rm x",
        "a && b",
        "line1\nline2",
        " leading space kept",
        "trailing \n",
    ];
    for part in rows {
        assert_eq!(
            match_text(&format!("{prefix}{part}")),
            Some(("chained_command", Some(part)))
        );
    }
    assert_eq!(category(prefix), None);
    assert_eq!(category(prefix.trim_end()), None);
    assert_eq!(category(&format!("x{prefix}rm")), None);
    assert_eq!(
        category(
            "This Bash command contains multiple operations. The following part requires approval:rm"
        ),
        None
    );
}
#[test]
fn unverifiable_command_text_is_exact() {
    let text = "A nested command in this command can't be checked before it runs";
    assert_eq!(match_text(text), Some(("unverifiable_command", None)));
    assert_eq!(category(&format!("{text}.")), None);
    assert_eq!(
        category("A nested command in this command can’t be checked before it runs"),
        None
    );
}
#[test]
fn path_safety_captures_the_path() {
    let wrap = |p: &str| {
        format!(
            "Claude requested permissions to read from {p}, which contains a suspicious Windows path pattern that requires manual approval."
        )
    };
    for path in ["C:\\Users\\x", "/a/b, c", "multi\nline", "é"] {
        assert_eq!(
            match_text(&wrap(path)),
            Some(("path_safety", Some(path))),
            "{path:?}"
        );
    }
    assert_eq!(category(&wrap("")), None);
    assert_eq!(category(&format!("{}x", wrap("p"))), None);
    assert_eq!(category(&wrap("p").replace("read from", "read to")), None);
}
#[test]
fn outside_working_directory_captures_the_path() {
    let wrap = |p: &str| {
        format!("Claude requested permissions to write to {p}, but you haven't granted it yet.")
    };
    for path in ["/etc/hosts", "a\nb", "x, y"] {
        assert_eq!(
            match_text(&wrap(path)),
            Some(("outside_working_directory", Some(path))),
            "{path:?}"
        );
    }
    assert_eq!(category(&wrap("")), None);
    assert_eq!(
        category("Claude requested permissions to write to /x, but you haven't granted it yet"),
        None
    );
}
#[test]
fn caller_rejected_text_is_exact() {
    assert_eq!(
        match_text("Caller rejected this exact action"),
        Some(("caller_rejected", None))
    );
    assert_eq!(category("Caller rejected this exact action."), None);
    assert_eq!(category("caller rejected this exact action"), None);
}
#[test]
fn harflow_policy_rejected_captures_a_snake_case_reason() {
    for reason in ["a", "path_outside_repo", "x1_y2", "a_"] {
        let text = format!("Harflow refused this action: {reason}");
        assert_eq!(
            match_text(&text),
            Some(("harflow_policy_rejected", Some(reason))),
            "{reason}"
        );
    }
    for reason in [
        "", "Upper", "1abc", "_a", "a-b", "a b", "a.", "a\n", "é", "aé", "A_b",
    ] {
        let text = format!("Harflow refused this action: {reason}");
        assert_eq!(category(&text), None, "{reason:?}");
    }
    assert_eq!(category("Harflow refused this action:a"), None);
    assert_eq!(category("Harflow refused this action"), None);
}
#[test]
fn legacy_markers_make_a_refusal_without_a_category() {
    for text in [
        "this command requires approval",
        "Error: THIS COMMAND REQUIRES APPROVAL (see docs)",
        "prefix This Command Requires Approval suffix",
        "contains brace with quote character",
        "Bash: Contains Brace With Quote Character in x",
    ] {
        assert!(is_refusal(text), "{text}");
        assert_eq!(category(text), None, "{text}");
    }
}
#[test]
fn is_refusal_follows_matchers_and_rejects_ordinary_text() {
    assert!(is_refusal("Caller rejected this exact action"));
    assert!(is_refusal("This command requires approval."));
    for text in [
        "",
        "File not found",
        "command requires approval",
        "this command requires  approval",
        "brace with quote",
        "Permission denied",
    ] {
        assert!(!is_refusal(text), "{text:?}");
    }
}
