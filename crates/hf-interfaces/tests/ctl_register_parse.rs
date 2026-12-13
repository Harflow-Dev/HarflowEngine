#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `register-artifact` argument grammar and help, compatible with the reference's argparse
//! (the expected texts were produced by running argparse on the same parser definition).
use hf_application::ctl::artifact_register::RegisterRequest;
use hf_interfaces::ctl::cli::{Parsed, UsageError, help_text, parse_ctl};

fn parse(list: &[&str]) -> Result<Parsed, UsageError> {
    let argv: Vec<String> = list.iter().map(ToString::to_string).collect();
    parse_ctl(&argv, true)
}

fn registered(list: &[&str]) -> (bool, RegisterRequest) {
    match parse(list).unwrap() {
        Parsed::Register(args) => (args.json, args.request),
        other => panic!("{other:?}"),
    }
}

fn request(path: &str, kind: &str, note: &str) -> RegisterRequest {
    RegisterRequest {
        path: path.into(),
        kind: kind.into(),
        note: note.into(),
    }
}

fn refused(list: &[&str]) -> (String, String) {
    let error = parse(list).unwrap_err();
    (error.program, error.message)
}

#[test]
fn every_option_spelling_argparse_accepts_is_accepted() {
    let expected = (true, request("a.txt", "log", "hi there"));
    for list in [
        vec![
            "register-artifact",
            "a.txt",
            "--kind=log",
            "--note=hi there",
            "--json",
        ],
        vec![
            "register-artifact",
            "--json",
            "--note",
            "hi there",
            "--kind",
            "log",
            "a.txt",
        ],
        vec![
            "register-artifact",
            "--k",
            "log",
            "--n",
            "hi there",
            "--j",
            "a.txt",
        ],
        vec![
            "register-artifact",
            "a.txt",
            "--ki=log",
            "--no=hi there",
            "--js",
        ],
    ] {
        assert_eq!(registered(&list), expected, "{list:?}");
    }
}

#[test]
fn the_note_defaults_to_empty_and_the_last_value_of_a_repeated_option_wins() {
    assert_eq!(
        registered(&["register-artifact", "p", "--kind", "other"]).1,
        request("p", "other", "")
    );
    let repeated = registered(&[
        "register-artifact",
        "--kind",
        "log",
        "--kind",
        "report",
        "--note",
        "a",
        "--note",
        "b",
        "p",
    ]);
    assert_eq!(repeated, (false, request("p", "report", "b")));
    assert_eq!(
        registered(&["register-artifact", "--kind", "log", "--no=", "p"])
            .1
            .note,
        ""
    );
}

#[test]
fn a_terminator_makes_a_dash_leading_path_positional() {
    let parsed = registered(&["register-artifact", "--kind", "log", "--", "-weird"]);
    assert_eq!(parsed.1.path, "-weird");
}

#[test]
fn every_kind_the_reference_accepts_parses_and_nothing_else_does() {
    for kind in ["screenshot", "log", "report", "other"] {
        assert_eq!(
            registered(&["register-artifact", "p", "--kind", kind])
                .1
                .kind,
            kind
        );
    }
}

#[test]
fn missing_required_arguments_are_listed_in_the_reference_order() {
    let program = "harflow-ctl register-artifact";
    let required = |names: &str| {
        (
            program.to_owned(),
            format!("the following arguments are required: {names}"),
        )
    };
    assert_eq!(refused(&["register-artifact"]), required("path, --kind"));
    assert_eq!(
        refused(&["register-artifact", "--kind", "log"]),
        required("path")
    );
    assert_eq!(refused(&["register-artifact", "a.txt"]), required("--kind"));
    assert_eq!(
        refused(&["register-artifact", "--note", "n"]),
        required("path, --kind")
    );
}

#[test]
fn an_unknown_kind_is_an_invalid_choice_even_with_a_missing_path() {
    let choices = "'screenshot', 'log', 'report', 'other'";
    for (kind, shown) in [("bogus", "'bogus'"), ("", "''"), ("Log", "'Log'")] {
        assert_eq!(
            refused(&["register-artifact", "a.txt", "--kind", kind]),
            (
                "harflow-ctl register-artifact".to_owned(),
                format!("argument --kind: invalid choice: {shown} (choose from {choices})")
            ),
            "{kind}"
        );
    }
    let (_, message) = refused(&["register-artifact", "--kind", "bogus"]);
    assert!(
        message.starts_with("argument --kind: invalid choice"),
        "{message}"
    );
}

#[test]
fn an_option_without_its_value_is_an_error() {
    for (list, name) in [
        (vec!["register-artifact", "a.txt", "--kind"], "--kind"),
        (
            vec!["register-artifact", "a.txt", "--kind", "log", "--note"],
            "--note",
        ),
        (
            vec![
                "register-artifact",
                "--kind",
                "log",
                "--note",
                "--json",
                "a",
            ],
            "--note",
        ),
    ] {
        assert_eq!(
            refused(&list),
            (
                "harflow-ctl register-artifact".to_owned(),
                format!("argument {name}: expected one argument")
            ),
            "{list:?}"
        );
    }
}

#[test]
fn extra_tokens_are_reported_by_the_top_level_parser() {
    for (list, extra) in [
        (
            vec!["register-artifact", "a.txt", "--kind", "log", "extra"],
            "extra",
        ),
        (vec!["register-artifact", "a", "b", "--kind", "log"], "b"),
        (
            vec!["register-artifact", "a.txt", "--kind", "log", "--bogus"],
            "--bogus",
        ),
    ] {
        assert_eq!(
            refused(&list),
            (
                "harflow-ctl".to_owned(),
                format!("unrecognized arguments: {extra}")
            ),
            "{list:?}"
        );
    }
}

#[test]
fn a_dash_leading_note_is_a_missing_value_as_in_argparse() {
    assert_eq!(
        refused(&["register-artifact", "--kind", "log", "--note", "-x", "a"]).1,
        "argument --note: expected one argument"
    );
}

#[test]
fn the_help_text_is_the_reference_text() {
    let expected = "\
usage: harflow-ctl register-artifact [-h] --kind {screenshot,log,report,other}
                                     [--note NOTE] [--json]
                                     path

Register an artifact reference. Retry catalog-preparation errors to advance
bounded caller indexing.

positional arguments:
  path

options:
  -h, --help            show this help message and exit
  --kind {screenshot,log,report,other}
  --note NOTE
  --json
";
    assert_eq!(help_text(Some("register-artifact")), expected);
    for flag in ["--help", "-h"] {
        let Parsed::Help(Some(command)) = parse(&["register-artifact", flag]).unwrap() else {
            panic!("{flag}");
        };
        assert_eq!(command, "register-artifact");
    }
    // Help wins over missing arguments.
    assert!(matches!(
        parse(&["register-artifact", "--kind", "log", "-h"]).unwrap(),
        Parsed::Help(Some(_))
    ));
}

#[test]
fn the_command_needs_the_store_reads_to_be_offered() {
    let argv: Vec<String> = ["register-artifact", "p", "--kind", "log"]
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(parse_ctl(&argv, true).is_ok());
    let error = parse_ctl(&argv, false).unwrap_err();
    assert!(
        error
            .message
            .starts_with("argument command: invalid choice: 'register-artifact'")
    );
}
