//! Argument parsing against the measured argparse behaviour.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;

fn parse_of(args: &[&str]) -> Parsed {
    parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
}

fn usage(args: &[&str]) -> String {
    match parse_of(args) {
        Parsed::Usage(message) => message,
        other => panic!("not a usage error: {other:?}"),
    }
}

#[test]
fn collects_options_in_order() {
    let Parsed::Run(options) = parse_of(&[
        "--client",
        "a,b",
        "--client=c",
        "--status",
        "--status",
        "--json",
        "--desktop-config",
        "x",
    ]) else {
        panic!("not a run")
    };
    assert_eq!(options.client, ["a,b", "c"]);
    assert!(options.status && options.json && !options.uninstall);
    assert_eq!(options.desktop_config.as_deref(), Some("x"));
}

#[test]
fn measured_usage_errors() {
    assert_eq!(
        usage(&["--status", "--uninstall"]),
        "argument --uninstall: not allowed with argument --status"
    );
    assert_eq!(
        usage(&["--uninstall", "--status"]),
        "argument --status: not allowed with argument --uninstall"
    );
    assert_eq!(
        usage(&["--client", "--"]),
        "argument --client: expected one argument"
    );
    assert_eq!(
        usage(&["--client", "-x"]),
        "argument --client: expected one argument"
    );
    assert_eq!(
        usage(&["--client", "-1e3"]),
        "argument --client: expected one argument"
    );
    assert_eq!(
        usage(&["--desktop-config"]),
        "argument --desktop-config: expected one argument"
    );
    assert_eq!(
        usage(&["--status", "--json=1"]),
        "argument --json: ignored explicit argument '1'"
    );
    assert_eq!(
        usage(&["--json="]),
        "argument --json: ignored explicit argument ''"
    );
    assert_eq!(
        usage(&["--help=1"]),
        "argument -h/--help: ignored explicit argument '1'"
    );
    assert_eq!(
        usage(&["foo", "--status", "-x=1"]),
        "unrecognized arguments: foo -x=1"
    );
    assert_eq!(
        usage(&["--status", "--", "--json"]),
        "unrecognized arguments: -- --json"
    );
    assert_eq!(usage(&["--stat"]), "unrecognized arguments: --stat");
}

#[test]
fn values_that_look_like_numbers_or_hold_spaces_are_accepted() {
    for value in ["-1", "-.5", "-a b", "-"] {
        let Parsed::Run(options) = parse_of(&["--client", value]) else {
            panic!("{value}")
        };
        assert_eq!(options.client, [value]);
    }
}

#[test]
fn help_wins_where_argparse_reaches_it_first() {
    assert_eq!(parse_of(&["--bogus", "-h"]), Parsed::Help);
    assert_eq!(parse_of(&["-h", "--status", "--uninstall"]), Parsed::Help);
    assert_eq!(parse_of(&["-hx", "--json"]), Parsed::Help);
    assert_eq!(parse_of(&["-hh"]), Parsed::Help);
    assert_eq!(
        usage(&["--status", "--uninstall", "-h"]),
        "argument --uninstall: not allowed with argument --status"
    );
    assert_eq!(
        usage(&["-h="]),
        "argument -h/--help: ignored explicit argument ''"
    );
    assert_eq!(
        usage(&["-hh=1"]),
        "argument -h/--help: ignored explicit argument '1'"
    );
}

#[test]
fn an_empty_client_value_is_kept_for_selection_to_reject() {
    let Parsed::Run(options) = parse_of(&["--client="]) else {
        panic!("not a run")
    };
    assert_eq!(options.client, [""]);
}
