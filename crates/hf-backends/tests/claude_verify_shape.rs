#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `verify` accepts what `plan` writes and refuses each mutation of it (claude.py assert_safe).
#[path = "claude_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::launch_options::{Freedom, StdinPlan};
use support::*;

#[test]
fn forbidden_and_unwritten_options_are_refused_in_every_shape() {
    for options in [live(Freedom::WriteInRepo), positional(Freedom::Publish)] {
        for flag in [
            "--strict-mcp-config",
            "--setting-sources",
            "--safe-mode",
            "--bare",
        ] {
            refused(
                &options,
                PROMPT,
                "flag would cut the agent off from inherited settings",
                |p| add(p, &[flag]),
            );
        }
        refused(
            &options,
            PROMPT,
            "--dangerously-skip-permissions discards the permission layer",
            |p| {
                add(p, &["--dangerously-skip-permissions"]);
            },
        );
        for flag in [
            "--add-dir",
            "--append-system-prompt",
            "--resume",
            "--permission-prompt-tool",
            "--permission-prompts",
            "--agents",
            "--settings",
        ] {
            refused(
                &options,
                PROMPT,
                "an option this backend does not write",
                |p| add(p, &[flag, "value"]),
            );
        }
        refused(
            &options,
            PROMPT,
            "an option this backend does not write",
            |p| add(p, &["--forward-subagent-text"]),
        );
    }
}

#[test]
fn stdin_bytes_must_equal_the_bound_prompt_exactly() {
    let long = "q".repeat(BIG);
    let same_length = "r".repeat(BIG);
    refused(
        &positional(Freedom::WriteInRepo),
        &long,
        "capped text stdin differs from the prompt",
        |p| {
            p.stdin = StdinPlan::PipeOnce(same_length.clone().into_bytes());
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        &long,
        "capped text stdin differs from the prompt",
        |p| {
            p.stdin = StdinPlan::PipeOnce(Vec::new());
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        &long,
        "capped text stdin differs from the prompt",
        |p| {
            let StdinPlan::PipeOnce(bytes) = &mut p.stdin else {
                panic!("pipe")
            };
            bytes.push(b'\n');
        },
    );
    refused(
        &live(Freedom::WriteInRepo),
        "abcd",
        "live input is not the canonical single prompt line",
        |p| {
            p.stdin = StdinPlan::Live(LineCodec.line("abce"));
        },
    );
    let two = [LineCodec.line("abcd"), LineCodec.line("abcd")].concat();
    refused(
        &live(Freedom::WriteInRepo),
        "abcd",
        "live input is not the canonical single prompt line",
        |p| {
            p.stdin = StdinPlan::Live(two);
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        "abcd",
        "positional prompt differs from the request or is too large",
        |p| {
            let last = p.args.len() - 1;
            p.args[last] = "abce".into();
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        "abcd",
        "expected exactly one positional argument",
        |p| {
            p.args.push("extra".into());
        },
    );
    refused(
        &positional(Freedom::WriteInRepo),
        "abcd",
        "expected exactly one positional argument",
        |p| {
            p.args.pop();
        },
    );
}

#[test]
fn the_stdin_shape_must_match_the_argument_layout() {
    let reason = "stdin shape does not match the argument layout";
    // Null input on a live layout, and the reverse.
    refused(&live(Freedom::WriteInRepo), PROMPT, reason, |p| {
        p.stdin = StdinPlan::Null
    });
    refused(&positional(Freedom::WriteInRepo), PROMPT, reason, |p| {
        p.stdin = StdinPlan::Live(LineCodec.line(PROMPT))
    });
    refused(&positional(Freedom::WriteInRepo), PROMPT, reason, |p| {
        p.stdin = StdinPlan::PipeOnce(PROMPT.into())
    });
    refused(&live(Freedom::WriteInRepo), PROMPT, reason, |p| {
        p.args.extend(["--".into(), "x".into()]);
    });
    // The same bytes as the prompt, but the layout still says stream-json.
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "wrong --input-format for the shape",
        |p| p.stdin = StdinPlan::PipeOnce(PROMPT.into()),
    );
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "unrecognised claude argv layout",
        |p| p.args[0] = "--print".into(),
    );
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "unrecognised claude argv layout",
        |p| p.args.clear(),
    );
}

#[test]
fn a_backend_environment_contribution_is_refused() {
    refused(
        &live(Freedom::WriteInRepo),
        PROMPT,
        "claude takes no environment contribution",
        |p| {
            p.env.push(("HARFLOW_X".into(), "1".into()));
        },
    );
}

/// The plan and the request disagree about the cap: a live plan for a capped request and the reverse.
#[test]
fn a_plan_whose_shape_disagrees_with_the_requested_cap_is_refused() {
    let session = session();
    let prompt = "Fix it";
    for (planned, requested) in [
        (live(Freedom::WriteInRepo), positional(Freedom::WriteInRepo)),
        (positional(Freedom::WriteInRepo), live(Freedom::WriteInRepo)),
    ] {
        let plan = plan_for(&planned, prompt);
        let request = LaunchRequest {
            session: Some(&session),
            prompt,
            cwd: "/tmp",
            options: &requested,
        };
        assert!(matches!(
            ClaudeLaunch::new(&LineCodec).verify(&request, &plan),
            Err(PlanRefusal::Unsafe(_))
        ));
    }
    // A cap value that differs from the request is also refused in the capped shape.
    let plan = plan_for(&options(Freedom::WriteInRepo, Some(2)), prompt);
    let requested = options(Freedom::WriteInRepo, Some(3));
    let request = LaunchRequest {
        session: Some(&session),
        prompt,
        cwd: "/tmp",
        options: &requested,
    };
    assert_eq!(
        ClaudeLaunch::new(&LineCodec).verify(&request, &plan),
        Err(PlanRefusal::Unsafe("--max-turns differs from the request"))
    );
}

#[test]
fn the_prompt_argument_index_is_set_only_for_the_positional_shape_and_must_be_last() {
    let planned = plan_for(&positional(Freedom::WriteInRepo), PROMPT);
    assert_eq!(planned.prompt_arg, Some(planned.args.len() - 1));
    assert_eq!(planned.args[planned.prompt_arg.unwrap()], PROMPT);
    assert_eq!(
        plan_for(&live(Freedom::WriteInRepo), PROMPT).prompt_arg,
        None
    );
    assert_eq!(
        plan_for(&positional_options_long(), &"x".repeat(BIG)).prompt_arg,
        None
    );
    let reason = "prompt argument does not match the stdin shape";
    let positional_options = positional(Freedom::WriteInRepo);
    refused(&positional_options, PROMPT, reason, |p| p.prompt_arg = None);
    refused(&positional_options, PROMPT, reason, |p| {
        p.prompt_arg = p.prompt_arg.map(|at| at - 1);
    });
    refused(&positional_options, PROMPT, reason, |p| {
        p.prompt_arg = p.prompt_arg.map(|at| at + 1);
    });
    refused(&live(Freedom::WriteInRepo), PROMPT, reason, |p| {
        p.prompt_arg = Some(p.args.len() - 1);
    });
    let long = "w".repeat(BIG);
    refused(&positional_options, &long, reason, |p| {
        p.prompt_arg = Some(0)
    });
}

fn positional_options_long() -> hf_domain::launch_options::LaunchOptions {
    positional(Freedom::Publish)
}

#[test]
fn malformed_utf8_one_shot_bytes_and_an_extra_live_block_are_refused() {
    let long = "q".repeat(BIG);
    refused(
        &positional(Freedom::WriteInRepo),
        &long,
        "capped text stdin differs from the prompt",
        |p| {
            let mut bytes = long.clone().into_bytes();
            bytes[0] = 0xff;
            p.stdin = StdinPlan::PipeOnce(bytes);
        },
    );
    // Still exactly one newline-terminated line, but with a real second element in its
    // content, each element encoded by the codec.
    let element = |text: &str| {
        let mut line = LineCodec.line(text);
        assert_eq!(line.pop(), Some(b'\n'));
        String::from_utf8(line).unwrap()
    };
    let two_blocks = format!(
        "{{\"content\":[{},{}]}}\n",
        element("abcd"),
        element("second")
    );
    assert_eq!(two_blocks.matches('\n').count(), 1);
    refused(
        &live(Freedom::WriteInRepo),
        "abcd",
        "live input is not the canonical single prompt line",
        |p| p.stdin = StdinPlan::Live(two_blocks.clone().into_bytes()),
    );
}
