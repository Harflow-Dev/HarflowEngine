#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `verify`: delimiters, the prompt token, stdin wiring, environment, session and cwd (codex.py assert_safe).
#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::codex::CodexLaunch;
use hf_domain::launch_options::{Freedom, LaunchOptions, StdinPlan, TurnCap};
use support::*;

const BIG_PROMPT: usize = BIG + 1;

fn write() -> LaunchOptions {
    full(Freedom::WriteInRepo, Some(true))
}

#[test]
fn delimiters_and_subcommands_cannot_be_confused() {
    let launch = write();
    refused(
        &launch,
        PROMPT,
        "no `--` separator before the prompt",
        |p| remove(p, "--", 1),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one positional argument after `--`",
        |p| p.args.push("--".into()),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one positional argument after `--`",
        |p| p.args.push("extra".into()),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one positional argument after `--`",
        |p| p.args.insert(1, "--".into()),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one positional argument after `--`",
        |p| {
            p.args.pop();
            fix_prompt_arg(p);
        },
    );
    // `resume` anywhere in an option-start position is refused; as a model value it is plain.
    refused(&launch, PROMPT, "resume is not a fresh launch", |p| {
        add(p, &["resume"])
    });
    refused(
        &launch,
        PROMPT,
        "resume must be the last token before `--`",
        |p| {
            p.args.insert(1, "resume".into());
            fix_prompt_arg(p);
        },
    );
    // The whole resume shape carries two positionals, which is refused before the walk.
    refused(
        &launch,
        PROMPT,
        "expected exactly one positional argument after `--`",
        |p| {
            let at = index_of(&p.args, "--");
            p.args
                .splice(at..at + 1, ["resume".into(), "--".into(), "tid".into()]);
        },
    );
    refused(&launch, PROMPT, "unrecognised codex argv layout", |p| {
        p.args.insert(0, "resume".into())
    });
    refused(&launch, PROMPT, "unrecognised codex argv layout", |p| {
        p.args.remove(0);
        fix_prompt_arg(p);
    });
    refused(&launch, PROMPT, "unrecognised codex argv layout", |p| {
        p.args.clear()
    });
}

#[test]
fn the_prompt_token_must_be_the_request_prompt() {
    let launch = write();
    refused(
        &launch,
        PROMPT,
        "positional prompt differs from the request",
        |p| *p.args.last_mut().unwrap() = "other".into(),
    );
    refused(
        &launch,
        PROMPT,
        "positional prompt differs from the request",
        |p| p.prompt_arg = None,
    );
    refused(
        &launch,
        PROMPT,
        "positional prompt differs from the request",
        |p| p.prompt_arg = Some(0),
    );
    refused(
        &launch,
        PROMPT,
        "positional prompt differs from the request",
        |p| *p.args.last_mut().unwrap() = "-".into(),
    );
    // A stdin prompt carried positionally would make codex wait on stdin forever.
    let long = "y".repeat(BIG_PROMPT);
    refused(
        &launch,
        &long,
        "positional prompt differs from the request",
        |p| {
            p.stdin = StdinPlan::Null;
            *p.args.last_mut().unwrap() = long.clone();
            p.prompt_arg = Some(p.args.len() - 1);
        },
    );
}

#[test]
fn stdin_shape_and_bytes_are_bound_to_the_request() {
    let launch = write();
    let stdin = "one-shot stdin differs from the prompt or its `-` tail";
    let long = "z".repeat(BIG_PROMPT);
    refused(&launch, &long, stdin, |p| {
        p.stdin = StdinPlan::PipeOnce(Vec::new())
    });
    refused(&launch, &long, stdin, |p| {
        p.stdin = StdinPlan::PipeOnce(b"other".to_vec())
    });
    refused(&launch, &long, stdin, |p| {
        p.stdin = StdinPlan::PipeOnce(long.as_bytes()[..BIG].to_vec())
    });
    refused(&launch, &long, stdin, |p| {
        p.prompt_arg = Some(p.args.len() - 1)
    });
    refused(&launch, &long, stdin, |p| {
        *p.args.last_mut().unwrap() = long.clone()
    });
    refused(&launch, "-", stdin, |p| {
        p.stdin = StdinPlan::PipeOnce(b"-x".to_vec())
    });
    // A short prompt must not be piped, whatever the bytes.
    refused(&launch, PROMPT, stdin, |p| {
        p.stdin = StdinPlan::PipeOnce(PROMPT.as_bytes().to_vec());
        *p.args.last_mut().unwrap() = "-".into();
        p.prompt_arg = None;
    });
    for live in [
        StdinPlan::Live(b"{}\n".to_vec()),
        StdinPlan::Live(Vec::new()),
    ] {
        refused(&launch, PROMPT, "codex has no live input", |p| {
            p.stdin = live
        });
    }
}

#[test]
fn environment_session_and_turn_cap_are_refused_directly() {
    let launch = write();
    for env in [
        vec![("X".to_owned(), "1".to_owned())],
        vec![("CODEX_HOME".into(), "/x".into())],
        vec![(String::new(), String::new())],
    ] {
        refused(
            &launch,
            PROMPT,
            "codex takes no environment contribution",
            |p| p.env = env,
        );
    }
    let plan = planned(&launch, PROMPT);
    let id = session();
    let planner = CodexLaunch::default();
    let with_session = LaunchRequest {
        session: Some(&id),
        prompt: PROMPT,
        cwd: CWD,
        options: &launch,
    };
    assert_eq!(
        planner.verify(&with_session, &plan),
        Err(PlanRefusal::Unsafe("codex mints its own session id"))
    );
    let mut capped = launch.clone();
    capped.max_turns = TurnCap::new(2);
    assert_eq!(verify(&capped, PROMPT, &plan), Err(PlanRefusal::Capability));
}

#[test]
fn cwd_is_bound_and_a_blank_one_has_no_directory() {
    let launch = options(Freedom::ReadOnly, None);
    let planner = CodexLaunch::default();
    let plan = planned(&launch, PROMPT);
    for cwd in ["/tmp/other", " ", ""] {
        assert!(
            matches!(
                planner.verify(&request(&launch, cwd, PROMPT), &plan),
                Err(PlanRefusal::Unsafe(_))
            ),
            "{cwd:?}"
        );
    }
}

#[test]
fn a_large_blank_prompt_cannot_be_piped() {
    // codex.py:784: `not invocation.initial_input.strip()`. The canonical options and `-- -` tail
    // are otherwise exactly what a piped plan carries.
    let launch = options(Freedom::ReadOnly, None);
    for fill in [" ", "\t", "\n", "\u{3000}"] {
        let blank = fill.repeat(BIG_PROMPT);
        let mut plan = planned(&launch, &"x".repeat(BIG_PROMPT));
        plan.stdin = StdinPlan::PipeOnce(blank.clone().into_bytes());
        assert_eq!(plan.prompt_arg, None);
        assert_eq!(plan.args.last().map(String::as_str), Some("-"));
        assert_eq!(
            verify(&launch, &blank, &plan),
            Err(PlanRefusal::Unsafe(
                "one-shot stdin differs from the prompt or its `-` tail"
            ))
        );
    }
}
