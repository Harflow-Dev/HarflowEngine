#![allow(clippy::unwrap_used)]

#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::codex::CodexLaunch;
use hf_domain::launch_options::{Freedom, StdinPlan, TurnCap};
use support::*;

const EMPTY_THREAD: PlanRefusal =
    PlanRefusal::Unsafe("resuming codex needs the thread id its first run reported");

#[test]
fn resume_argv_binds_the_thread_and_prompt() {
    let planner = CodexLaunch::default();
    let options = full(Freedom::WriteInRepo, Some(true));
    let request = request(&options, CWD, PROMPT);
    let mut resume = planner.plan_resume(&request, "tid").unwrap();
    assert_eq!(
        args(&resume),
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "-C",
            CWD,
            "-s",
            "workspace-write",
            "-c",
            "approval_policy=\"never\"",
            "-c",
            "sandbox_workspace_write.network_access=true",
            "-m",
            "gpt-x",
            "-c",
            "model_reasoning_effort=\"xhigh\"",
            "resume",
            "--",
            "tid",
            PROMPT,
        ]
    );
    assert_eq!(resume.stdin, StdinPlan::Null);
    assert_eq!(resume.prompt_arg, Some(18));
    assert_eq!(planner.verify_resume(&request, "tid", &resume), Ok(()));
    assert!(planner.verify(&request, &resume).is_err());
    let start = planner.plan(&request).unwrap();
    assert!(planner.verify_resume(&request, "tid", &start).is_err());
    assert_eq!(
        planner.verify_resume(&request, "other", &resume),
        Err(PlanRefusal::Unsafe("thread id differs from the request"))
    );

    resume.prompt_arg = Some(17);
    assert_eq!(
        planner.verify_resume(&request, "tid", &resume),
        Err(PlanRefusal::Unsafe(
            "positional prompt differs from the request"
        ))
    );
}

#[test]
fn resume_stdin_is_bound_to_the_prompt() {
    let planner = CodexLaunch::default();
    let options = options(Freedom::ReadOnly, None);
    let request = request(&options, CWD, "-");
    let mut resume = planner.plan_resume(&request, "--").unwrap();
    assert!(args(&resume).ends_with(&["resume", "--", "--", "-"]));
    assert_eq!(resume.prompt_arg, None);
    assert_eq!(resume.stdin, StdinPlan::PipeOnce(b"-".to_vec()));
    assert_eq!(planner.verify_resume(&request, "--", &resume), Ok(()));

    resume.stdin = StdinPlan::PipeOnce(b"other".to_vec());
    assert_eq!(
        planner.verify_resume(&request, "--", &resume),
        Err(PlanRefusal::Unsafe(
            "one-shot stdin differs from the prompt or its `-` tail"
        ))
    );
}

#[test]
fn only_the_builder_refuses_a_blank_positional_prompt() {
    // As for starts and in Python: the final check compares the prompt, the builder rejects a blank one.
    let planner = CodexLaunch::default();
    let options = options(Freedom::ReadOnly, None);
    let mut resume = planner
        .plan_resume(&request(&options, CWD, PROMPT), "tid")
        .unwrap();
    for blank in ["", " \n"] {
        let request = request(&options, CWD, blank);
        *resume.args.last_mut().unwrap() = blank.into();
        assert_eq!(
            planner.plan_resume(&request, "tid"),
            Err(PlanRefusal::InvalidPrompt)
        );
        assert_eq!(planner.verify_resume(&request, "tid", &resume), Ok(()));
    }
}

#[test]
fn resume_refuses_empty_thread_then_session_then_turn_cap() {
    let planner = CodexLaunch::default();
    let options = options(Freedom::ReadOnly, None);
    let valid = request(&options, CWD, PROMPT);
    let mut resume = planner.plan_resume(&valid, "tid").unwrap();
    let thread_arg = resume.prompt_arg.unwrap() - 1;
    resume.args[thread_arg].clear();
    assert_eq!(
        planner.verify_resume(&valid, "", &resume),
        Err(EMPTY_THREAD)
    );
    resume.args[thread_arg] = "tid".into();

    let capped = hf_domain::launch_options::LaunchOptions {
        max_turns: TurnCap::new(3),
        ..options.clone()
    };
    let id = session();
    let cap = request(&capped, CWD, PROMPT);
    let with_session = LaunchRequest {
        session: Some(&id),
        ..cap
    };
    for (req, thread, refusal) in [
        (&with_session, "", EMPTY_THREAD),
        (
            &with_session,
            "tid",
            PlanRefusal::Unsafe("codex mints its own session id"),
        ),
        (&cap, "tid", PlanRefusal::Capability),
    ] {
        assert_eq!(planner.plan_resume(req, thread), Err(refusal));
        assert_eq!(planner.verify_resume(req, thread, &resume), Err(refusal));
    }
}
