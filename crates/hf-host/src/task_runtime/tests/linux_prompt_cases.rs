//! Owner integration for the injected Linux Claude prompt policy.
use super::{
    harness::{
        Ctx, Outcome, Script, Seed, WriterConfig, drive_case, start_owner_with_prompt_policy,
        with_case,
    },
    launch_seed::{Tamper, build_with_policy, prepare, record},
    owner_cases::started,
    serial_case,
};
use crate::task_runtime::binding::LiveCodec;
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::launch_options::{ClaudePromptPolicy, Freedom, LaunchOptions, StdinShape, TurnCap};
use std::rc::Rc;

fn capped() -> LaunchOptions {
    LaunchOptions {
        freedom: Freedom::WriteInRepo,
        max_turns: TurnCap::new(3),
        model: None,
        reasoning_effort: None,
        network: None,
    }
}

fn planned_args(
    seed: &Seed,
    prompt: &str,
    options: &LaunchOptions,
    policy: ClaudePromptPolicy,
) -> Vec<String> {
    let codec = LiveCodec;
    let request = LaunchRequest {
        session: seed.invitation.session.as_ref(),
        prompt,
        cwd: &seed.invitation.cwd,
        options,
    };
    ClaudeLaunch::with_policy(&codec, policy)
        .plan(&request)
        .unwrap()
        .args
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_injected_linux_policy_pipes_a_small_capped_prompt_to_the_fake_child_and_closes_stdin() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::linux_prompt_cases::an_injected_linux_policy_pipes_a_small_capped_prompt_to_the_fake_child_and_closes_stdin",
    );
    let _serial = serial_case();
    let policy = ClaudePromptPolicy::LinuxStdin;
    let prompt = "--option-shaped 😀 日";
    let options = capped();
    let ctx = Ctx::new("launch-linux-policy");
    let seed = build_with_policy(
        &ctx,
        "readall,init,text,result,exit:0",
        &options,
        prompt,
        &Tamper::default(),
        policy,
    );
    prepare(&seed).expect("Linux declaration passes T0");
    let script = Rc::new(Script::default());
    let case =
        start_owner_with_prompt_policy(&ctx, &seed, &WriterConfig::default(), &script, policy);
    let ((outcome, input_bytes, input_closed), reply) = with_case(&ctx, case, |case| {
        let outcome = drive_case(&mut case.runtime);
        (outcome, case.runtime.input_bytes, case.runtime.input_closed)
    });
    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(started(reply), seed.binding.task.as_str());
    let observed = record(&ctx);
    assert_eq!(observed.argv, planned_args(&seed, prompt, &options, policy));
    assert!(!observed.argv.iter().any(|arg| arg.contains(prompt)));
    assert_eq!(observed.stdin_kind, "pipe");
    assert_eq!(observed.stdin, prompt.as_bytes());
    assert_eq!((input_bytes, input_closed), (prompt.len() as u64, true));
    let metadata = hf_interfaces::task_runtime::decode_metadata(&seed.intent.metadata).unwrap();
    let launch = metadata.launch.expect("declared launch metadata");
    assert_eq!(launch.shape, StdinShape::PipeOnce);
    assert_eq!(
        launch.backend,
        hf_domain::launch_options::LaunchBackend::Claude(policy)
    );
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
}
