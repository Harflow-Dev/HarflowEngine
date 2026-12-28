#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::vibe::VibeLaunch;
use hf_domain::{
    launch_options::{Freedom, LaunchOptions, ReasoningEffort, StdinPlan, StdinShape, TurnCap},
    task_launch::CliSessionId,
};

const START_SESSION: PlanRefusal = PlanRefusal::Unsafe("vibe mints its own session id");
const EMPTY_RESUME: PlanRefusal =
    PlanRefusal::Unsafe("resuming vibe needs the session id its first run reported");
const OUTER_WHITESPACE: PlanRefusal =
    PlanRefusal::Unsafe("vibe trims outer whitespace from a piped prompt");

fn request<'a>(options: &'a LaunchOptions, prompt: &'a str) -> LaunchRequest<'a> {
    LaunchRequest {
        options,
        prompt,
        cwd: "/work tree",
        session: None,
    }
}

#[test]
fn literal_start_and_resume_arguments_for_all_freedoms() {
    for (freedom, agent) in [
        (Freedom::ReadOnly, "ask"),
        (Freedom::WriteInRepo, "accept-edits"),
        (Freedom::Publish, "auto-approve"),
        (Freedom::Unrestricted, "auto-approve"),
    ] {
        for turns in [None, TurnCap::new(3)] {
            let options = LaunchOptions {
                freedom,
                max_turns: turns,
                ..LaunchOptions::legacy()
            };
            let large = "é".repeat(16_385);
            for (prompt, piped) in [("--option\ntext ", false), (large.as_str(), true)] {
                let request = request(&options, prompt);
                for resume in [false, true] {
                    let mut expected = vec![
                        "--output",
                        "streaming",
                        "--trust",
                        "--agent",
                        agent,
                        "--workdir",
                        "/work tree",
                    ];
                    if turns.is_some() {
                        expected.extend(["--max-turns", "3"]);
                    }
                    if resume {
                        expected.extend(["--resume", "session-1"]);
                    }
                    let prefix_len = expected.len();
                    expected.push(if piped {
                        "--prompt="
                    } else {
                        "--prompt=--option\ntext "
                    });
                    let plan = if resume {
                        let plan = VibeLaunch.plan_resume(&request, "session-1").unwrap();
                        VibeLaunch
                            .verify_resume(&request, "session-1", &plan)
                            .unwrap();
                        plan
                    } else {
                        let plan = VibeLaunch.plan(&request).unwrap();
                        VibeLaunch.verify(&request, &plan).unwrap();
                        plan
                    };
                    assert_eq!(plan.args, expected);
                    assert_eq!(plan.env, [("VIBE_CLI".to_owned(), "python".to_owned())]);
                    if piped {
                        assert_eq!(plan.stdin, StdinPlan::PipeOnce(large.as_bytes().to_vec()));
                        assert_eq!(plan.prompt_arg, None);
                        assert_eq!(plan.shape(), StdinShape::PipeOnce);
                        assert_eq!(plan.template().unwrap(), expected);
                    } else {
                        assert_eq!(plan.stdin, StdinPlan::Null);
                        assert_eq!(plan.prompt_arg, Some(prefix_len));
                        assert_eq!(plan.shape(), StdinShape::Positional);
                        assert_eq!(plan.template().unwrap(), &expected[..prefix_len]);
                    }
                }
            }
        }
    }
}

#[test]
fn unsupported_options_and_unsafe_values_are_refused() {
    let base = LaunchOptions::legacy();
    for options in [
        LaunchOptions {
            model: Some("model".into()),
            ..base.clone()
        },
        LaunchOptions {
            model: Some(String::new()),
            ..base.clone()
        },
        LaunchOptions {
            reasoning_effort: Some(ReasoningEffort::Low),
            ..base.clone()
        },
        LaunchOptions {
            network: Some(false),
            ..base.clone()
        },
    ] {
        let request = request(&options, "prompt");
        assert_eq!(VibeLaunch.plan(&request), Err(PlanRefusal::Capability));
        assert_eq!(
            VibeLaunch.plan_resume(&request, "session"),
            Err(PlanRefusal::Capability)
        );
    }
    assert_eq!(
        VibeLaunch.plan(&request(&base, " \n\t")),
        Err(PlanRefusal::InvalidPrompt)
    );
    let large = format!("{} ", "x".repeat(32_768));
    assert_eq!(
        VibeLaunch.plan(&request(&base, &large)),
        Err(OUTER_WHITESPACE)
    );
    for value in ["", " \t", "-flag"] {
        let request = LaunchRequest {
            cwd: value,
            ..request(&base, "prompt")
        };
        assert!(matches!(
            VibeLaunch.plan(&request),
            Err(PlanRefusal::Unsafe("invalid vibe --workdir value"))
        ));
    }
    let request = request(&base, "prompt");
    assert_eq!(VibeLaunch.plan_resume(&request, ""), Err(EMPTY_RESUME));
    for id in [" \t", "-flag"] {
        assert!(matches!(
            VibeLaunch.plan_resume(&request, id),
            Err(PlanRefusal::Unsafe("invalid vibe --resume value"))
        ));
    }
}

#[test]
fn competing_invalid_inputs_preserve_refusal_order() {
    let base = LaunchOptions::legacy();
    let model = LaunchOptions {
        model: Some("model".into()),
        ..base.clone()
    };
    let network = LaunchOptions {
        network: Some(false),
        ..base.clone()
    };
    let effort = LaunchOptions {
        reasoning_effort: Some(ReasoningEffort::Low),
        ..base
    };
    let outer = format!(" {}", "x".repeat(32_768));
    for (options, prompt, cwd, expected) in [
        (&effort, " ", "/repo", PlanRefusal::Capability),
        (&network, " ", "/repo", PlanRefusal::Capability),
        (&model, " ", "/repo", PlanRefusal::InvalidPrompt),
        (&model, &outer, "/repo", OUTER_WHITESPACE),
        (&model, "prompt", "-flag", PlanRefusal::Capability),
    ] {
        let request = LaunchRequest {
            cwd,
            ..request(options, prompt)
        };
        assert_eq!(VibeLaunch.plan(&request), Err(expected));
        assert_eq!(VibeLaunch.plan_resume(&request, "session"), Err(expected));
    }
    let session = CliSessionId::new("6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10".into()).unwrap();
    let request = request(&effort, "prompt");
    assert_eq!(VibeLaunch.plan_resume(&request, ""), Err(EMPTY_RESUME));
    let supplied = LaunchRequest {
        session: Some(&session),
        ..request
    };
    assert_eq!(VibeLaunch.plan(&supplied), Err(START_SESSION));
}

#[test]
fn verification_refuses_each_plan_mismatch_and_wrong_resume_identity() {
    let options = LaunchOptions::legacy();
    let request = request(&options, "prompt");
    let canonical = VibeLaunch.plan(&request).unwrap();
    let changes = [
        hf_domain::launch_options::LaunchPlan {
            args: Vec::new(),
            ..canonical.clone()
        },
        hf_domain::launch_options::LaunchPlan {
            stdin: StdinPlan::PipeOnce(b"prompt".to_vec()),
            ..canonical.clone()
        },
        hf_domain::launch_options::LaunchPlan {
            env: Vec::new(),
            ..canonical.clone()
        },
        hf_domain::launch_options::LaunchPlan {
            prompt_arg: None,
            ..canonical
        },
    ];
    for plan in changes {
        assert!(matches!(
            VibeLaunch.verify(&request, &plan),
            Err(PlanRefusal::Unsafe(_))
        ));
    }
    let resume = VibeLaunch.plan_resume(&request, "session-1").unwrap();
    assert!(VibeLaunch.verify(&request, &resume).is_err());
    assert!(
        VibeLaunch
            .verify_resume(&request, "session-2", &resume)
            .is_err()
    );
}
