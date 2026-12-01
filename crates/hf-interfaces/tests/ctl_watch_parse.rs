#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Public argument contract for the task-list invalidation wait.
use hf_interfaces::ctl::cli::{Parsed, help_text, parse_ctl};

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

#[test]
fn options_preserve_cursor_presence_and_last_occurrence() {
    let Parsed::Watch(parsed) = parse_ctl(
        &args(&[
            "task-list-watch",
            "--cursor",
            "first",
            "--wait-seconds=3",
            "--cursor=",
            "--wait-seconds",
            "4",
            "--json",
        ]),
        true,
    )
    .expect("valid watch arguments") else {
        panic!("watch command should parse")
    };
    assert_eq!(parsed.cursor.as_deref(), Some(""));
    assert_eq!(parsed.wait_seconds, 4);
    assert!(parsed.json);

    let Parsed::Watch(no_cursor) = parse_ctl(&args(&["task-list-watch", "--json"]), true).unwrap()
    else {
        panic!("watch command should parse")
    };
    assert_eq!(no_cursor.cursor, None);
    assert_eq!(no_cursor.wait_seconds, 30);
}

#[test]
fn dash_prefixed_values_with_spaces_and_python_integer_whitespace_are_preserved() {
    let Parsed::Watch(parsed) = parse_ctl(
        &args(&[
            "task-list-watch",
            "--cursor",
            "-a b",
            "--wait-seconds",
            "-0 ",
            "--json",
        ]),
        true,
    )
    .expect("space-containing values are not option tokens") else {
        panic!("watch command should parse")
    };
    assert_eq!(parsed.cursor.as_deref(), Some("-a b"));
    assert_eq!(parsed.wait_seconds, 0);
    assert!(parsed.json);
}

#[test]
fn help_and_invalid_occurrences_follow_canonical_precedence() {
    assert_eq!(
        parse_ctl(&args(&["task-list-watch", "--help"]), true).unwrap(),
        Parsed::Help(Some("task-list-watch"))
    );
    // Integer conversion happens at each occurrence, before help can take effect.
    for values in [
        vec!["task-list-watch", "--wait-seconds", "bad", "--help"],
        vec![
            "task-list-watch",
            "--wait-seconds=2",
            "--wait-seconds=bad",
            "--help",
        ],
        vec![
            "task-list-watch",
            "--wait-seconds=bad",
            "--wait-seconds=2",
            "--json",
        ],
    ] {
        assert!(parse_ctl(&args(&values), true).is_err(), "{values:?}");
    }
    // Range validation follows surplus-argument validation and the required literal --json.
    let missing_json =
        parse_ctl(&args(&["task-list-watch", "--wait-seconds=31"]), true).unwrap_err();
    assert!(missing_json.message.contains("--json"), "{missing_json:?}");
    let extra = parse_ctl(
        &args(&["task-list-watch", "--wait-seconds=31", "extra", "--json"]),
        true,
    )
    .unwrap_err();
    assert!(
        extra.message.contains("unrecognized arguments"),
        "{extra:?}"
    );
    let range = parse_ctl(
        &args(&["task-list-watch", "--wait-seconds=31", "--json"]),
        true,
    )
    .unwrap_err();
    assert!(range.message.contains("0..30"), "{range:?}");
}

#[test]
fn json_option_accepts_unique_prefix_and_rejects_unparsed_tokens() {
    assert!(parse_ctl(&args(&["task-list-watch"]), true).is_err());
    let Parsed::Watch(short_json) = parse_ctl(&args(&["task-list-watch", "--j"]), true).unwrap()
    else {
        panic!("unique --j prefix should set parsed json")
    };
    assert!(short_json.json);
    for values in [
        vec!["task-list-watch", "--cursor=--json"],
        vec!["task-list-watch", "--", "--json"],
    ] {
        assert!(parse_ctl(&args(&values), true).is_err(), "{values:?}");
    }
    assert!(parse_ctl(&args(&["task-list-watch", "--json"]), true).is_ok());
}

#[test]
fn extras_are_reported_in_encounter_order() {
    let error = parse_ctl(
        &args(&["task-list-watch", "first", "--bogus", "second", "--json"]),
        true,
    )
    .unwrap_err();
    assert_eq!(
        error.message,
        "unrecognized arguments: first --bogus second"
    );
}

#[test]
fn command_help_lists_the_canonical_watch_options() {
    assert_eq!(
        help_text(Some("task-list-watch")),
        concat!(
            "usage: harflow-ctl task-list-watch [-h] [--cursor CURSOR]\n",
            "                                   [--wait-seconds WAIT_SECONDS] [--json]\n\n",
            "options:\n",
            "  -h, --help            show this help message and exit\n",
            "  --cursor CURSOR       opaque boundary from a previous\n",
            "                        baseline/changed/timeout/reset\n",
            "  --wait-seconds WAIT_SECONDS\n",
            "                        wait ceiling 0..30 (default 30); ignored without\n",
            "                        --cursor\n",
            "  --json                required\n",
        )
    );
}

#[test]
fn unavailable_platform_uses_the_existing_invalid_choice_path() {
    let error = parse_ctl(&args(&["task-list-watch", "--json"]), false).unwrap_err();
    assert!(error.message.contains("invalid choice: 'task-list-watch'"));
}
