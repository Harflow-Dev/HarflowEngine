#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The refusals `run` decides before any state root is touched: their order, exact texts and exit
//! codes in text and `--json` mode (ctl.py:1658-1666).
#[path = "ctl_run_support/mod.rs"]
mod support;

use hf_interfaces::ctl::dispatch::Outcome;
use serde_json::{Value, json};
use support::*;

const ONE_MIB: usize = 1_048_576;
const BACKEND_TEXT: &str = "Only the claude backend can be started by this engine build.";
const SIZE_TEXT: &str = "Prompt must be at most 1 MiB and contain no NUL character.";
const MODEL_TEXT: &str =
    "model must be at most 2048 bytes, contain no control character and not start with '-'";
const EMPTY_TEXT: &str = "prompt must be a non-empty string";

/// Both renderings of one refusal, checked together: the text one and the `--json` one.
fn refused(services: &Services, argv: &[String]) -> String {
    let text = run(services, argv);
    assert_eq!(text.code, 1, "{argv:?}");
    assert!(text.stdout.is_empty());
    let message = text
        .stderr
        .strip_prefix("harflow-ctl: error: ")
        .and_then(|m| m.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("{}", text.stderr))
        .to_owned();
    let mut json_argv = argv.to_vec();
    json_argv.push("--json".into());
    let structured = run(services, &json_argv);
    assert_eq!((structured.code, structured.stderr.as_str()), (1, ""));
    assert_eq!(structured.stdout.lines().count(), 1);
    let document: Value = serde_json::from_str(&structured.stdout).unwrap();
    assert_eq!(document["format"], "harflow.ctl");
    assert_eq!(
        document["error"],
        json!({"code": "invalid_params", "message": message})
    );
    assert!(document.get("result").is_none());
    message
}
fn refused_with(extra: &[&str]) -> String {
    refused(&Services::new(), &run_args("hello", extra))
}

#[test]
fn a_refusal_before_the_state_root_never_resolves_it_or_runs_the_executor() {
    let services = Services::new();
    for argv in [
        run_args(" ", &[]),
        run_args("hello", &["--freedom", "bogus"]),
        run_args("hello", &["--max-turns", "0"]),
        run_args("hello", &["--network", "false"]),
        run_args("hello\0", &[]),
        run_args("hello", &["--model", "-x"]),
    ] {
        refused(&services, &argv);
    }
    assert_eq!(
        (services.root_calls.get(), services.run_calls.get()),
        (0, 0)
    );
}

#[test]
fn a_blank_prompt_is_judged_first_even_with_a_bad_backend_and_bad_options() {
    let mut argv = args(&[
        "run",
        "--backend",
        "codex",
        "--repo",
        "/repo",
        "--prompt",
        "\u{1c} \u{3000}",
    ]);
    argv.extend(args(&["--freedom", "bogus", "--max-turns", "0"]));
    assert_eq!(refused(&Services::new(), &argv), EMPTY_TEXT);
    for blank in ["", "   ", "\t\n", "\u{1f}", "\u{a0}\u{2028}"] {
        assert_eq!(
            refused(&Services::new(), &run_args(blank, &[])),
            EMPTY_TEXT,
            "{blank:?}"
        );
    }
    // Zero-width characters are not blank to Python's strip().
    let services = Services::new();
    assert_eq!(run(&services, &run_args("\u{200b}", &[])).code, 0);
}

#[test]
fn the_backend_is_judged_before_the_options() {
    let argv = args(&[
        "run",
        "--backend",
        "codex",
        "--repo",
        "/repo",
        "--prompt",
        "hi",
        "--freedom",
        "bogus",
    ]);
    assert_eq!(refused(&Services::new(), &argv), BACKEND_TEXT);
    // A backend the build knows by name but the services do not provide is the same refusal.
    let unknown = Services {
        known: false,
        ..Services::new()
    };
    assert_eq!(
        refused(&unknown, &run_args("hi", &["--max-turns", "0"])),
        BACKEND_TEXT
    );
    let long = args(&[
        "run",
        "--backend",
        "codex",
        "--repo",
        "/repo",
        "--prompt",
        &"x".repeat(ONE_MIB + 1),
    ]);
    assert_eq!(refused(&Services::new(), &long), BACKEND_TEXT);
}

#[test]
fn the_options_are_judged_in_the_order_freedom_cap_effort_model_network() {
    let order = [
        (
            &[
                "--freedom",
                "bogus",
                "--max-turns",
                "0",
                "--reasoning-effort",
                "max",
                "--network",
                "false",
            ][..],
            "unknown freedom 'bogus'; expected one of ['read_only', 'write_in_repo', 'publish', 'unrestricted']",
        ),
        (
            &[
                "--max-turns",
                "0",
                "--reasoning-effort",
                "max",
                "--network",
                "false",
            ][..],
            "max_turns must be >= 1, got 0",
        ),
        (
            &["--reasoning-effort", "max", "--network", "false"][..],
            "unknown reasoning_effort 'max'; expected one of ['low', 'medium', 'high', 'xhigh']",
        ),
        (
            &["--network", "false"][..],
            "the claude backend has no network barrier of its own to raise, so network=False cannot be honoured; omit it, or use a backend whose capabilities report network_control.can_block",
        ),
    ];
    for (extra, expected) in order {
        assert_eq!(refused_with(extra), expected, "{extra:?}");
    }
}

#[test]
fn integer_refusals_render_python_decimals() {
    assert_eq!(
        refused_with(&["--max-turns", "-170141183460469231731687303715884105729"]),
        "max_turns must be >= 1, got -170141183460469231731687303715884105729"
    );
    assert_eq!(
        refused_with(&["--max-turns", " +0_0 "]),
        "max_turns must be >= 1, got 0"
    );
    assert_eq!(
        refused_with(&["--max-turns", "-1"]),
        "max_turns must be >= 1, got -1"
    );
    // Above i64::MAX is refused only after every Python check, so a bad effort comes first.
    let over = "9223372036854775808";
    assert_eq!(
        refused_with(&["--max-turns", over]),
        format!("max_turns must be at most 9223372036854775807, got {over}")
    );
    assert!(
        refused_with(&["--max-turns", over, "--reasoning-effort", "max"])
            .starts_with("unknown reasoning_effort")
    );
    assert!(
        refused_with(&["--max-turns", over, "--network", "false"]).contains("no network barrier")
    );
    let services = Services::new();
    assert_eq!(
        run(
            &services,
            &run_args("hi", &["--max-turns", "9223372036854775807"])
        )
        .code,
        0
    );
}

#[test]
fn the_default_freedom_applies_to_an_empty_or_absent_freedom_for_the_network_check() {
    let services = Services::new();
    for extra in [
        &[][..],
        &["--freedom", ""][..],
        &["--freedom", "publish", "--network", "true"][..],
    ] {
        assert_eq!(run(&services, &run_args("hi", extra)).code, 0, "{extra:?}");
    }
    assert_eq!(services.run_calls.get(), 3);
    assert_eq!(
        services.request.borrow().as_ref().unwrap().network,
        Some(true)
    );
}

#[test]
fn the_prompt_size_and_nul_are_judged_after_the_options_and_before_the_model() {
    let big = "x".repeat(ONE_MIB + 1);
    assert_eq!(refused(&Services::new(), &run_args(&big, &[])), SIZE_TEXT);
    assert_eq!(refused(&Services::new(), &run_args("a\0b", &[])), SIZE_TEXT);
    assert_eq!(
        refused(&Services::new(), &run_args(&big, &["--freedom", "bogus"]))
            .split(';')
            .next()
            .unwrap(),
        "unknown freedom 'bogus'"
    );
    assert_eq!(
        refused(&Services::new(), &run_args(&big, &["--model", "-x"])),
        SIZE_TEXT
    );
    // Multi-byte characters count as bytes against the same limit.
    let wide = "\u{e9}".repeat(ONE_MIB / 2 + 1);
    assert_eq!(refused(&Services::new(), &run_args(&wide, &[])), SIZE_TEXT);
    assert_eq!(
        run(
            &Services::new(),
            &run_args(&"\u{e9}".repeat(ONE_MIB / 2), &[])
        )
        .code,
        0
    );
}

#[test]
fn a_model_the_cli_could_misread_or_the_store_cannot_hold_is_refused() {
    let text = |model: &str| refused_with(&["--model", model]);
    for bad in [
        "-x",
        "-",
        "a\nb",
        "a\u{7f}",
        "a\u{85}",
        "\t",
        &"m".repeat(2049),
        &"\u{e9}".repeat(1025),
    ] {
        assert_eq!(text(bad), MODEL_TEXT, "{bad:?}");
    }
    let services = Services::new();
    for good in [
        "",
        "sonnet",
        "claude-opus-4",
        "a-b",
        &"m".repeat(2048),
        &"\u{e9}".repeat(1024),
        "caf\u{e9} \u{65e5}\u{672c}",
    ] {
        let outcome = run(&services, &run_args("hi", &["--model", good]));
        assert_eq!(outcome.code, 0, "{good:?}: {}", outcome.stderr);
        assert_eq!(
            services.request.borrow().as_ref().unwrap().model.as_deref(),
            Some(good)
        );
    }
}

#[test]
fn an_option_refusal_precedes_the_model_check() {
    assert!(refused_with(&["--model", "-x", "--freedom", "bogus"]).starts_with("unknown freedom"));
}

#[test]
fn a_valid_request_reaches_the_state_root_and_then_the_executor_once() {
    let services = Services::new();
    let argv = run_args(
        "hi",
        &[
            "--freedom",
            "read_only",
            "--max-turns",
            "3",
            "--model",
            "m",
            "--reasoning-effort",
            "low",
            "--network",
            "true",
        ],
    );
    let outcome = run(&services, &argv);
    assert_eq!(
        outcome,
        Outcome {
            stdout: format!("{TASK}\n"),
            stderr: outcome.stderr.clone(),
            code: 0
        }
    );
    assert_eq!(
        (services.root_calls.get(), services.run_calls.get()),
        (1, 1)
    );
    let request = services.request.borrow().clone().unwrap();
    assert_eq!(request.freedom.as_deref(), Some("read_only"));
    assert_eq!(request.max_turns.map(|n| n.digits), Some("3".into()));
}

#[test]
fn an_invalid_state_root_is_judged_last_and_exits_one() {
    let services = Services {
        root_ok: false,
        ..Services::new()
    };
    assert_eq!(
        refused(&services, &run_args("hi", &[])),
        "Invalid state root."
    );
    assert_eq!(services.run_calls.get(), 0);
    // Every earlier refusal wins over the root.
    assert_eq!(
        refused(&services, &run_args("hi", &["--freedom", "bogus"]))
            .split(';')
            .next()
            .unwrap(),
        "unknown freedom 'bogus'"
    );
}

#[test]
fn codex_run_keeps_the_public_refusal_bytes() {
    let services = Services::new();
    let argv = args(&[
        "run",
        "--backend",
        "codex",
        "--repo",
        "/repo",
        "--prompt",
        "hi",
    ]);
    let outcome = run(&services, &argv);
    assert_eq!(outcome.code, 1);
    assert!(outcome.stdout.is_empty());
    assert_eq!(
        outcome.stderr,
        "harflow-ctl: error: Only the claude backend can be started by this engine build.\n"
    );
    assert_eq!(refused(&services, &argv), BACKEND_TEXT);
    assert_eq!(
        (services.root_calls.get(), services.run_calls.get()),
        (0, 0)
    );
}
