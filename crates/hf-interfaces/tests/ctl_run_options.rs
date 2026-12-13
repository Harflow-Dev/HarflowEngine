#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `harflow-ctl run` option syntax: the new launch options, their argparse texts and duplicates.
#[path = "ctl_run_support/mod.rs"]
mod support;

use hf_application::ctl::task_run::RunRequest;
use hf_domain::py_int::PyInt;
use hf_interfaces::ctl::cli::{Parsed, UsageError, parse_ctl};
use support::*;

fn parse(extra: &[&str]) -> Result<RunRequest, UsageError> {
    match parse_ctl(&run_args("hello", extra), true)? {
        Parsed::Run { request, .. } => Ok(request),
        _ => panic!("not a run"),
    }
}
fn int(negative: bool, digits: &str) -> PyInt {
    PyInt {
        negative,
        digits: digits.into(),
    }
}
fn refusal(extra: &[&str]) -> (String, String) {
    let e = parse(extra).unwrap_err();
    (e.program, e.message)
}

#[test]
fn no_launch_option_leaves_every_member_unset() {
    let request = parse(&[]).unwrap();
    assert_eq!(
        (
            request.freedom,
            request.max_turns,
            request.model,
            request.reasoning_effort,
            request.network
        ),
        (None, None, None, None, None)
    );
}

#[test]
fn every_launch_option_is_carried_verbatim() {
    let request = parse(&[
        "--freedom",
        "publish",
        "--max-turns",
        "7",
        "--model",
        "claude-x",
        "--reasoning-effort",
        "xhigh",
        "--network",
        "true",
    ])
    .unwrap();
    assert_eq!(request.freedom.as_deref(), Some("publish"));
    assert_eq!(request.max_turns, Some(int(false, "7")));
    assert_eq!(request.model.as_deref(), Some("claude-x"));
    assert_eq!(request.reasoning_effort.as_deref(), Some("xhigh"));
    assert_eq!(request.network, Some(true));
    assert_eq!(parse(&["--network", "false"]).unwrap().network, Some(false));
    // The check, not the parser, judges values: unknown ones pass through unchanged.
    let raw = parse(&[
        "--freedom",
        "bogus",
        "--reasoning-effort",
        "max",
        "--model",
        "",
    ])
    .unwrap();
    assert_eq!(raw.freedom.as_deref(), Some("bogus"));
    assert_eq!(raw.reasoning_effort.as_deref(), Some("max"));
    assert_eq!(raw.model.as_deref(), Some(""));
    assert_eq!(
        parse(&["--freedom", ""]).unwrap().freedom.as_deref(),
        Some("")
    );
}

#[test]
fn the_attached_value_spelling_is_accepted_for_the_new_options() {
    let request = parse(&[
        "--max-turns=3",
        "--model=m",
        "--network=false",
        "--reasoning-effort=low",
    ])
    .unwrap();
    assert_eq!(request.max_turns, Some(int(false, "3")));
    assert_eq!(
        (
            request.model.as_deref(),
            request.network,
            request.reasoning_effort.as_deref()
        ),
        (Some("m"), Some(false), Some("low"))
    );
}

#[test]
fn max_turns_texts_parse_as_python_int_does() {
    for (text, expected) in [
        ("7", int(false, "7")),
        (" 7", int(false, "7")),
        ("7 ", int(false, "7")),
        ("+7", int(false, "7")),
        ("0_7", int(false, "7")),
        ("1_000", int(false, "1000")),
        ("007", int(false, "7")),
        ("-3", int(true, "3")),
        ("0", int(false, "0")),
        ("-0", int(false, "0")),
        ("\u{663}", int(false, "3")),
        ("9223372036854775808", int(false, "9223372036854775808")),
        (
            "-170141183460469231731687303715884105729",
            int(true, "170141183460469231731687303715884105729"),
        ),
    ] {
        assert_eq!(
            parse(&["--max-turns", text]).unwrap().max_turns,
            Some(expected),
            "{text:?}"
        );
    }
}

#[test]
fn bad_max_turns_texts_use_the_argparse_message() {
    for (text, shown) in [
        ("x", "'x'"),
        ("", "''"),
        ("1.5", "'1.5'"),
        ("0x10", "'0x10'"),
        ("7e1", "'7e1'"),
        ("_7", "'_7'"),
        ("7_", "'7_'"),
        ("1__0", "'1__0'"),
        ("+-7", "'+-7'"),
        ("- 7", "'- 7'"),
        ("it's", "\"it's\""),
    ] {
        let (program, message) = refusal(&["--max-turns", text]);
        assert_eq!(program, "harflow-ctl run");
        assert_eq!(
            message,
            format!("argument --max-turns: invalid int value: {shown}"),
            "{text:?}"
        );
    }
    let (_, over_limit) = refusal(&["--max-turns", &"9".repeat(4301)]);
    assert!(over_limit.starts_with("argument --max-turns: invalid int value: '9999"));
    assert!(parse(&["--max-turns", &"9".repeat(4300)]).is_ok());
}

#[test]
fn network_accepts_only_the_exact_lowercase_choices() {
    for (text, shown) in [
        ("maybe", "'maybe'"),
        ("True", "'True'"),
        ("FALSE", "'FALSE'"),
        ("", "''"),
        ("yes", "'yes'"),
        ("1", "'1'"),
        (" true", "' true'"),
    ] {
        let (program, message) = refusal(&["--network", text]);
        assert_eq!(program, "harflow-ctl run");
        assert_eq!(
            message,
            format!("argument --network: invalid choice: {shown} (choose from 'true', 'false')"),
            "{text:?}"
        );
    }
}

#[test]
fn a_repeated_launch_option_is_refused_in_every_spelling() {
    for pair in [
        ["--max-turns", "1", "--max-turns", "2"],
        ["--model", "a", "--model", "b"],
        ["--network", "true", "--network", "false"],
        ["--reasoning-effort", "low", "--reasoning-effort", "high"],
        ["--freedom", "publish", "--freedom", "publish"],
    ] {
        assert_eq!(
            refusal(&pair),
            ("harflow-ctl".into(), "duplicate run option".into()),
            "{pair:?}"
        );
    }
    assert_eq!(
        refusal(&["--model=a", "--model", "b"]).1,
        "duplicate run option"
    );
    assert_eq!(
        refusal(&["--max-turns", "1", "--max-turns=1"]).1,
        "duplicate run option"
    );
}

#[test]
fn a_missing_or_option_like_value_is_a_usage_error() {
    assert_eq!(refusal(&["--max-turns"]).1, "run option requires a value");
    assert_eq!(
        refusal(&["--model", "--network", "true"]).1,
        "run option requires a value"
    );
    assert_eq!(
        refusal(&["--network", "--json"]).1,
        "run option requires a value"
    );
    // A value that begins with a single dash is a value.
    assert_eq!(
        parse(&["--model", "-x"]).unwrap().model.as_deref(),
        Some("-x")
    );
}

#[test]
fn argparse_failures_exit_two_without_touching_state_or_the_executor() {
    let services = Services::new();
    for extra in [&["--max-turns", "x"][..], &["--network", "maybe"]] {
        let outcome = run(&services, &run_args("hello", extra));
        assert_eq!(outcome.code, 2);
        assert!(
            outcome
                .stderr
                .starts_with("harflow-ctl run: error: argument --"),
            "{}",
            outcome.stderr
        );
        assert!(outcome.stdout.is_empty());
    }
    let mut json = run_args("hello", &["--max-turns", "x"]);
    json.push("--json".into());
    let outcome = run(&services, &json);
    assert_eq!(outcome.code, 2);
    assert!(outcome.stdout.contains("invalid int value: 'x'"));
    assert_eq!(
        (services.root_calls.get(), services.run_calls.get()),
        (0, 0)
    );
}

#[test]
fn the_help_usage_names_every_launch_option() {
    let help = hf_interfaces::ctl::cli::help_text(Some("run"));
    for token in [
        "--freedom read_only|write_in_repo|publish|unrestricted",
        "--model MODEL",
        "--max-turns N",
        "--reasoning-effort low|medium|high|xhigh",
        "--network true|false",
        "--background-requirement required|incidental",
    ] {
        assert!(help.contains(token), "{token}: {help}");
    }
}
