#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `verify` accepts what `plan` writes and refuses each mutation of it (claude.py assert_safe).
#[path = "claude_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::launch_options::{Freedom, ReasoningEffort, StdinPlan};
use support::*;

#[test]
fn every_planned_shape_and_freedom_verifies() {
    let mut full = options(Freedom::Publish, None);
    full.model = Some("sonnet".into());
    full.reasoning_effort = Some(ReasoningEffort::High);
    assert_eq!(verdict(&full, PROMPT, |_| {}), Ok(()));
    for freedom in Freedom::ALL {
        for cap in [None, Some(5)] {
            for prompt in [PROMPT.to_owned(), "x".repeat(BIG), "\u{e9}".repeat(20_000)] {
                assert_eq!(
                    verdict(&options(freedom, cap), &prompt, |_| {}),
                    Ok(()),
                    "{freedom:?} {cap:?}"
                );
            }
        }
    }
}

#[test]
fn attached_equals_aliases_and_unknown_tokens_are_refused() {
    let unrecognised = "unrecognised option token";
    let write = live(Freedom::WriteInRepo);
    refused(&write, PROMPT, unrecognised, |p| {
        let at = index_of(&p.args, "--permission-mode");
        p.args
            .splice(at..at + 2, ["--permission-mode=acceptEdits".to_owned()]);
    });
    refused(&write, PROMPT, unrecognised, |p| {
        replace(p, "--disallowedTools", "--disallowed-tools")
    });
    refused(&live(Freedom::Publish), PROMPT, unrecognised, |p| {
        replace(p, "--allowedTools", "--allowed-tools")
    });
    refused(&write, PROMPT, unrecognised, |p| {
        replace(p, "--include-partial-messages", "--include-partial")
    });
    refused(&write, PROMPT, unrecognised, |p| {
        add(p, &["--model=sonnet"])
    });
    refused(&write, PROMPT, unrecognised, |p| add(p, &["stray"]));
    refused(&write, PROMPT, unrecognised, |p| add(p, &["-v"]));
}

#[test]
fn duplicate_flags_are_refused() {
    let write = live(Freedom::WriteInRepo);
    refused(
        &write,
        PROMPT,
        "boolean flag must appear exactly once",
        |p| add(p, &["--verbose"]),
    );
    refused(
        &write,
        PROMPT,
        "boolean flag must appear exactly once",
        |p| {
            p.args.retain(|a| a != "--include-partial-messages");
        },
    );
    refused(&write, PROMPT, "--output-format must be stream-json", |p| {
        add(p, &["--output-format", "stream-json"])
    });
    refused(
        &write,
        PROMPT,
        "--permission-mode does not match the freedom",
        |p| add(p, &["--permission-mode", "plan"]),
    );
    refused(
        &write,
        PROMPT,
        "--disallowedTools does not match the freedom",
        |p| {
            let at = index_of(&p.args, "--disallowedTools");
            let pair = p.args[at..at + 2].to_vec();
            p.args.extend(pair);
        },
    );
    let mut model = live(Freedom::WriteInRepo);
    model.model = Some("m".into());
    refused(&model, PROMPT, "--model differs from the request", |p| {
        add(p, &["--model", "m"])
    });
    refused(&write, PROMPT, "exactly one matching --session-id", |p| {
        add(p, &["--session-id", SESSION])
    });
}

#[test]
fn a_mode_or_tool_list_that_disagrees_with_the_freedom_is_refused() {
    let mode = "--permission-mode does not match the freedom";
    refused(&live(Freedom::ReadOnly), PROMPT, mode, |p| {
        let at = index_of(&p.args, "--permission-mode");
        p.args[at + 1] = "bypassPermissions".into();
    });
    refused(&live(Freedom::Unrestricted), PROMPT, mode, |p| {
        let at = index_of(&p.args, "--permission-mode");
        p.args[at + 1] = "plan".into();
    });
    // Deny patterns at publish, and the allow-list where it does not belong.
    refused(
        &live(Freedom::Publish),
        PROMPT,
        "--disallowedTools does not match the freedom",
        |p| {
            add(
                p,
                &["--disallowedTools", "Bash(git commit:*),Bash(git push:*)"],
            );
        },
    );
    for freedom in [
        Freedom::ReadOnly,
        Freedom::WriteInRepo,
        Freedom::Unrestricted,
    ] {
        refused(
            &live(freedom),
            PROMPT,
            "--allowedTools does not match the freedom",
            |p| {
                add(p, &["--allowedTools", "Bash(git commit:*)"]);
            },
        );
    }
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "--disallowedTools does not match the freedom",
        |p| {
            let at = index_of(&p.args, "--disallowedTools");
            p.args[at + 1] = "Bash(git commit:*)".into();
        },
    );
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "--disallowedTools does not match the freedom",
        |p| {
            let at = index_of(&p.args, "--disallowedTools");
            p.args.drain(at..at + 2);
        },
    );
    refused(
        &live(Freedom::Publish),
        PROMPT,
        "--allowedTools does not match the freedom",
        |p| {
            let at = index_of(&p.args, "--allowedTools");
            p.args.drain(at..at + 2);
        },
    );
}

#[test]
fn a_cap_and_an_input_format_must_match_the_stdin_shape() {
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "--max-turns differs from the request",
        |p| add(p, &["--max-turns", "3"]),
    );
    refused(
        &positional(Freedom::WriteInRepo),
        PROMPT,
        "--max-turns differs from the request",
        |p| {
            let at = index_of(&p.args, "--max-turns");
            p.args.drain(at..at + 2);
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        PROMPT,
        "--max-turns differs from the request",
        |p| {
            let at = index_of(&p.args, "--max-turns");
            p.args[at + 1] = "3".into();
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        PROMPT,
        "wrong --input-format for the shape",
        |p| add(p, &["--input-format", "text"]),
    );
    refused(
        &positional(Freedom::WriteInRepo),
        PROMPT,
        "wrong --input-format for the shape",
        |p| add(p, &["--input-format", "stream-json"]),
    );
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "wrong --input-format for the shape",
        |p| {
            let at = index_of(&p.args, "--input-format");
            p.args[at + 1] = "text".into();
        },
    );
    let long = "y".repeat(BIG);
    refused(
        &positional(Freedom::WriteInRepo),
        &long,
        "wrong --input-format for the shape",
        |p| {
            let at = index_of(&p.args, "--input-format");
            p.args[at + 1] = "stream-json".into();
        },
    );
}

#[test]
fn a_positional_over_32_kib_is_refused_even_when_it_equals_the_prompt() {
    let long = "z".repeat(BIG);
    let options = positional(Freedom::WriteInRepo);
    refused(
        &options,
        &long,
        "positional prompt differs from the request or is too large",
        |p| {
            p.args.truncate(p.args.len() - 2 - 2);
            p.args.extend([
                "--session-id".into(),
                SESSION.into(),
                "--".into(),
                long.clone(),
            ]);
            p.stdin = StdinPlan::Null;
        },
    );
}

#[test]
fn a_value_that_claude_would_parse_as_an_option_is_refused() {
    let reason = "option value that claude would parse as an option";
    let mut model = live(Freedom::WriteInRepo);
    model.model = Some("-opus".into());
    refused(&model, PROMPT, reason, |_| {});
    let mut effort = live(Freedom::WriteInRepo);
    effort.reasoning_effort = Some(ReasoningEffort::Low);
    refused(&effort, PROMPT, reason, |p| {
        let at = index_of(&p.args, "--effort");
        p.args[at + 1] = "-low".into();
    });
    refused(&live(Freedom::WriteInRepo), PROMPT, reason, |p| {
        let at = index_of(&p.args, "--session-id");
        p.args[at + 1] = format!("-{SESSION}");
    });
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "option without a value",
        |p| {
            p.args.truncate(p.args.len() - 1);
        },
    );
}

#[test]
fn a_missing_or_blank_session_is_refused() {
    let options = live(Freedom::WriteInRepo);
    let plan = plan_for(&options, PROMPT);
    let request = LaunchRequest {
        session: None,
        prompt: PROMPT,
        cwd: "/tmp",
        options: &options,
    };
    assert!(matches!(
        ClaudeLaunch::new(&LineCodec).verify(&request, &plan),
        Err(PlanRefusal::Unsafe(_))
    ));
    refused(&options, PROMPT, "option without a value", |p| {
        let at = index_of(&p.args, "--session-id");
        p.args.truncate(at + 1);
    });
    refused(&options, PROMPT, "exactly one matching --session-id", |p| {
        let at = index_of(&p.args, "--session-id");
        p.args.drain(at..at + 2);
    });
    refused(&options, PROMPT, "exactly one matching --session-id", |p| {
        let at = index_of(&p.args, "--session-id");
        p.args[at + 1] = "6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c11".into();
    });
}
