#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Injected Claude prompt transport policy behavior, independent of host selection.
#[path = "claude_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::launch_options::{ClaudePromptPolicy, Freedom, StdinPlan, StdinShape};
use support::*;

const LIMIT: usize = 32 * 1024;

fn capped() -> hf_domain::launch_options::LaunchOptions {
    options(Freedom::WriteInRepo, Some(3))
}

#[test]
fn linux_policy_pipes_every_capped_prompt_with_exact_bytes_and_no_prompt_argv() {
    let policy = ClaudePromptPolicy::LinuxStdin;
    let prompts = [
        "small prompt".to_owned(),
        "t".repeat(LIMIT),
        "l".repeat(LIMIT + 1),
        "--dangerously-skip-permissions".to_owned(),
        "multibyte: 😀 日 é".to_owned(),
    ];
    let options = capped();
    for prompt in prompts {
        let plan = plan_for_policy(&options, &prompt, policy);
        assert_eq!(plan.shape(), StdinShape::PipeOnce, "{prompt:?}");
        assert_eq!(plan.stdin, StdinPlan::PipeOnce(prompt.as_bytes().to_vec()));
        assert!(!plan.args.iter().any(|arg| arg == &prompt), "{prompt:?}");
        assert!(!plan.args.iter().any(|arg| arg == "--"), "{prompt:?}");
        assert!(
            !plan.args.iter().any(|arg| arg.contains(&prompt)),
            "{prompt:?}"
        );
        assert_eq!(value_of(&plan.args, "--input-format"), Some("text"));
        let session = session();
        let request = LaunchRequest {
            session: Some(&session),
            prompt: &prompt,
            cwd: "/tmp",
            options: &options,
        };
        assert_eq!(
            ClaudeLaunch::with_policy(&LineCodec, policy).verify(&request, &plan),
            Ok(()),
            "{prompt:?}"
        );
    }
}

#[test]
fn linux_policy_keeps_uncapped_live_input_and_refuses_positional_fixture_layouts() {
    let policy = ClaudePromptPolicy::LinuxStdin;
    let uncapped = options(Freedom::WriteInRepo, None);
    let plan = plan_for_policy(&uncapped, "uncapped prompt", policy);
    assert_eq!(plan.shape(), StdinShape::Live);
    assert_eq!(value_of(&plan.args, "--input-format"), Some("stream-json"));

    let session = session();
    let request = LaunchRequest {
        session: Some(&session),
        prompt: "fixture prompt",
        cwd: "/tmp",
        options: &capped(),
    };
    let mac_plan = plan_for(&capped(), "fixture prompt");
    assert!(
        ClaudeLaunch::with_policy(&LineCodec, policy)
            .verify(&request, &mac_plan)
            .is_err()
    );
}
