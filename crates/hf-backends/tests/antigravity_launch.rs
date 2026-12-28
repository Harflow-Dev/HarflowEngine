#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal},
    task_launch::LiveInputCodecPort,
};
use hf_backends::antigravity::AntigravityLaunch;
use hf_domain::{
    launch_options::{Freedom, LaunchOptions, ReasoningEffort, StdinPlan, TurnCap},
    task_launch::{CliSessionId, LaunchRefusal},
};

struct Codec(Option<&'static [u8]>);

impl LiveInputCodecPort for Codec {
    fn encode_user_line(&self, prompt: &str) -> Result<Vec<u8>, LaunchRefusal> {
        assert_eq!(prompt, "prompt");
        self.0.map(<[u8]>::to_vec).ok_or(LaunchRefusal::Codec)
    }
}

fn request(options: &LaunchOptions) -> LaunchRequest<'_> {
    LaunchRequest {
        options,
        prompt: "prompt",
        cwd: "/work tree",
        session: None,
    }
}

#[test]
fn literal_arguments_for_start_and_resume() {
    let planner = AntigravityLaunch::new(&Codec(Some(b"encoded\n")));
    for (freedom, flags) in [
        (Freedom::ReadOnly, &["--mode", "plan"][..]),
        (Freedom::WriteInRepo, &["--mode", "accept-edits"][..]),
        (Freedom::Publish, &["--dangerously-skip-permissions"][..]),
        (
            Freedom::Unrestricted,
            &["--dangerously-skip-permissions"][..],
        ),
    ] {
        for model in [None, Some(""), Some(" "), Some("gemini")] {
            for effort in [
                None,
                Some(ReasoningEffort::Low),
                Some(ReasoningEffort::Medium),
                Some(ReasoningEffort::High),
            ] {
                let options = LaunchOptions {
                    freedom,
                    model: model.map(str::to_owned),
                    reasoning_effort: effort,
                    ..LaunchOptions::legacy()
                };
                let request = request(&options);
                let mut args = vec![
                    "--output-format",
                    "stream-json",
                    "--input-format",
                    "stream-json",
                    "--add-dir",
                    "/work tree",
                ];
                args.extend_from_slice(flags);
                if let Some(model) = model.filter(|m| !m.is_empty()) {
                    args.extend(["--model", model]);
                }
                if let Some(effort) = effort {
                    args.extend(["--effort", effort.as_str()]);
                }
                let start = planner.plan(&request).unwrap();
                assert_eq!(start.args, args);
                planner.verify(&request, &start).unwrap();
                args.extend(["--conversation", "conversation"]);
                let resume = planner.plan_resume(&request, "conversation").unwrap();
                assert_eq!(resume.args, args);
                planner
                    .verify_resume(&request, "conversation", &resume)
                    .unwrap();
                for plan in [start, resume] {
                    assert_eq!(plan.stdin, StdinPlan::Live(b"encoded\n".to_vec()));
                    assert_eq!(plan.prompt_arg, None);
                    assert!(plan.env.is_empty());
                }
            }
        }
    }
}

#[test]
fn refusal_order_and_session_presence() {
    let planner = AntigravityLaunch::new(&Codec(None));
    let sentinel = CliSessionId::new("6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10".into()).unwrap();
    let mut options = LaunchOptions {
        max_turns: TurnCap::new(2),
        reasoning_effort: Some(ReasoningEffort::Xhigh),
        network: Some(false),
        model: Some("-model".into()),
        ..LaunchOptions::legacy()
    };
    let supplied = LaunchRequest {
        session: Some(&sentinel),
        ..request(&options)
    };
    let minted = Err(PlanRefusal::Unsafe(
        "antigravity mints its own conversation id",
    ));
    assert_eq!(planner.plan(&supplied), minted);
    assert_eq!(planner.plan_resume(&supplied, "id"), minted);
    assert_eq!(
        planner.plan_resume(&request(&options), ""),
        Err(PlanRefusal::Unsafe(
            "resuming antigravity needs the conversation id its first run reported"
        ))
    );
    fn blank(options: &LaunchOptions) -> LaunchRequest<'_> {
        LaunchRequest {
            prompt: " \t",
            ..request(options)
        }
    }
    assert_eq!(planner.plan(&blank(&options)), Err(PlanRefusal::Capability));
    options.max_turns = None;
    assert_eq!(
        planner.plan(&blank(&options)),
        Err(PlanRefusal::InvalidPrompt)
    );
    assert_eq!(
        planner.plan(&request(&options)),
        Err(PlanRefusal::Capability)
    );
    options.reasoning_effort = None;
    fn bad_dir(options: &LaunchOptions) -> LaunchRequest<'_> {
        LaunchRequest {
            cwd: "-dir",
            ..request(options)
        }
    }
    assert_eq!(
        planner.plan(&bad_dir(&options)),
        Err(PlanRefusal::Capability)
    );
    options.network = None;
    let reason = |result| match result {
        Err(PlanRefusal::Unsafe(reason)) => reason,
        other => panic!("expected unsafe refusal, got {other:?}"),
    };
    let dir = reason(planner.plan(&bad_dir(&options)));
    let model = reason(planner.plan(&request(&options)));
    assert_eq!(dir, "invalid antigravity --add-dir value");
    assert_eq!(model, "invalid antigravity --model value");
    assert_eq!(reason(planner.plan_resume(&bad_dir(&options), "-id")), dir);
    assert_eq!(
        reason(planner.plan_resume(&request(&options), "-id")),
        model
    );
    options.model = None;
    let id = reason(planner.plan_resume(&request(&options), "-id"));
    assert_eq!(id, "invalid antigravity --conversation value");
    assert_eq!(reason(planner.plan_resume(&request(&options), " \t")), id);
}

#[test]
fn verification_rejects_every_plan_field_mismatch() {
    let options = LaunchOptions::legacy();
    let request = request(&options);
    let planner = AntigravityLaunch::new(&Codec(Some(b"encoded\n")));
    for session in [None, Some("id")] {
        let canonical = match session {
            Some(id) => planner.plan_resume(&request, id),
            None => planner.plan(&request),
        }
        .unwrap();
        let mut changes = [
            canonical.clone(),
            canonical.clone(),
            canonical.clone(),
            canonical,
        ];
        changes[0].args.clear();
        changes[1].env.push(("X".into(), "1".into()));
        changes[2].stdin = StdinPlan::Live(b"different\n".to_vec());
        changes[3].prompt_arg = Some(0);
        let reasons = [
            "antigravity arguments differ from the request",
            "antigravity environment differs from the request",
            "antigravity stdin differs from the request",
            "antigravity prompt index differs from the request",
        ];
        for (plan, reason) in changes.into_iter().zip(reasons) {
            let refusal = match session {
                Some(id) => planner.verify_resume(&request, id, &plan),
                None => planner.verify(&request, &plan),
            };
            assert_eq!(refusal, Err(PlanRefusal::Unsafe(reason)));
        }
    }
}

#[test]
fn codec_failure_or_invalid_frames_are_refused() {
    let options = LaunchOptions::legacy();
    let request = request(&options);
    for bytes in [
        None,
        Some(&b""[..]),
        Some(b"\n"),
        Some(b"a\nb\n"),
        Some(b"a"),
        Some(b"a\0\n"),
    ] {
        let codec = Codec(bytes);
        let planner = AntigravityLaunch::new(&codec);
        assert_eq!(planner.plan(&request), Err(PlanRefusal::Codec), "{bytes:?}");
        assert_eq!(
            planner.plan_resume(&request, "id"),
            Err(PlanRefusal::Codec),
            "{bytes:?}"
        );
    }
}
