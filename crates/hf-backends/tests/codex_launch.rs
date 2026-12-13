#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Codex planner: capability record, argv per freedom, network, model and effort, prompt
//! placement and stdin shape, refusal order and the neutral launch check (codex.py 3ce4b9d).
#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::{
    BackendLaunchPlanner, LaunchRequest, PlanRefusal, check_launch_options,
};
use hf_backends::codex::{CODEX_CAPABILITIES, CodexLaunch};
use hf_domain::{
    backend_capabilities::SystemGuidance,
    launch_options::{
        CapabilityRefusal, Freedom, LaunchOptions, RawLaunchOptions, ReasoningEffort, StdinPlan,
        StdinShape, TurnCap,
    },
    py_int,
};
use support::*;

const APPROVAL: &str = "approval_policy=\"never\"";
const ENABLE: &str = "sandbox_workspace_write.network_access=true";
const DISABLE: &str = "sandbox_workspace_write.network_access=false";

#[test]
fn the_capability_record_matches_python() {
    let caps = &CODEX_CAPABILITIES;
    assert_eq!((caps.name, caps.binary), ("codex", "codex"));
    for (field, value) in [
        ("tracks_background_tasks", caps.tracks_background_tasks),
        ("supports_auto_continue", caps.supports_auto_continue),
        ("chooses_session_id", caps.chooses_session_id),
        ("supports_turn_cap", caps.supports_turn_cap),
        ("reports_cost_usd", caps.reports_cost_usd),
        ("per_command_deny", caps.per_command_deny),
        ("supports_live_input", caps.supports_live_input),
        (
            "live_input_message_is_turn",
            caps.live_input_message_is_turn,
        ),
        ("resume_may_start_fresh", caps.resume_may_start_fresh),
    ] {
        assert!(!value, "{field}");
    }
    assert!(caps.os_sandbox && caps.supports_model_selection && caps.supports_caller_approvals);
    assert_eq!(caps.system_guidance, Some(SystemGuidance::FirstTurnSticky));
    let effort = &caps.reasoning_effort;
    assert!(
        effort.accepts_parameter && effort.accepted_in_real_run && !effort.levels_change_behaviour
    );
    assert_eq!(effort.levels, &ReasoningEffort::ALL);
    assert_eq!(effort.native_flag, "-c model_reasoning_effort");
    assert_eq!(effort.caveats.len(), 2);
    let control = &caps.network_control;
    assert_eq!(
        control.can_enable,
        &[
            Freedom::WriteInRepo,
            Freedom::Publish,
            Freedom::Unrestricted
        ]
    );
    assert_eq!(
        control.can_block,
        &[Freedom::ReadOnly, Freedom::WriteInRepo, Freedom::Publish]
    );
    assert_eq!(control.caveats.len(), 1);
}

#[test]
fn argv_per_freedom_and_network_cell() {
    // (freedom, network, sandbox, network pair)
    let cells = [
        (Freedom::ReadOnly, None, "read-only", None),
        (Freedom::ReadOnly, Some(false), "read-only", None),
        (Freedom::WriteInRepo, None, "workspace-write", Some(DISABLE)),
        (
            Freedom::WriteInRepo,
            Some(true),
            "workspace-write",
            Some(ENABLE),
        ),
        (
            Freedom::WriteInRepo,
            Some(false),
            "workspace-write",
            Some(DISABLE),
        ),
        (Freedom::Publish, None, "workspace-write", Some(ENABLE)),
        (
            Freedom::Publish,
            Some(true),
            "workspace-write",
            Some(ENABLE),
        ),
        (
            Freedom::Publish,
            Some(false),
            "workspace-write",
            Some(DISABLE),
        ),
        (Freedom::Unrestricted, None, "danger-full-access", None),
        (
            Freedom::Unrestricted,
            Some(true),
            "danger-full-access",
            None,
        ),
    ];
    for (freedom, network, sandbox, pair) in cells {
        let plan = planned(&options(freedom, network), "p");
        let mut expected = vec![
            "exec",
            "--json",
            "--skip-git-repo-check",
            "-C",
            CWD,
            "-s",
            sandbox,
            "-c",
            APPROVAL,
        ];
        expected.extend(pair.into_iter().flat_map(|p| ["-c", p]));
        expected.extend(["--", "p"]);
        assert_eq!(args(&plan), expected, "{freedom:?} {network:?}");
        assert_eq!(plan.stdin, StdinPlan::Null);
        assert_eq!(plan.prompt_arg, Some(plan.args.len() - 1));
        assert_eq!(plan.shape(), StdinShape::Positional);
        assert!(plan.env.is_empty());
        let template = plan.template().unwrap();
        assert_eq!(template.last().map(String::as_str), Some("--"));
    }
}

#[test]
fn model_and_effort_follow_the_network_pair_in_python_order() {
    for effort in ReasoningEffort::ALL {
        let mut launch = full(Freedom::Publish, None);
        launch.reasoning_effort = Some(effort);
        let plan = planned(&launch, "p");
        let level = format!("model_reasoning_effort=\"{}\"", effort.as_str());
        assert_eq!(
            args(&plan),
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "-C",
                CWD,
                "-s",
                "workspace-write",
                "-c",
                APPROVAL,
                "-c",
                ENABLE,
                "-m",
                "gpt-x",
                "-c",
                level.as_str(),
                "--",
                "p"
            ]
        );
    }
    // An empty model adds no `-m`; a model named `resume` is a plain model.
    let mut launch = options(Freedom::ReadOnly, None);
    launch.model = Some(String::new());
    assert!(!args(&planned(&launch, "p")).contains(&"-m"));
    launch.model = Some("resume".into());
    let plan = planned(&launch, "p");
    assert_eq!(&args(&plan)[9..11], ["-m", "resume"]);
    assert_eq!(verify(&launch, "p", &plan), Ok(()));
}

#[test]
fn prompts_move_to_stdin_strictly_above_32768_utf8_bytes() {
    let launch = options(Freedom::ReadOnly, None);
    for (prompt, piped) in [
        ("a".repeat(BIG), false),
        ("a".repeat(BIG + 1), true),
        ("\u{e9}".repeat(BIG / 2), false),
        ("\u{e9}".repeat(BIG / 2 + 1), true),
        ("-".to_owned(), true),
        ("--".to_owned(), false),
        ("-x".to_owned(), false),
        ("--sandbox".to_owned(), false),
        ("a -- b".to_owned(), false),
        ("resume".to_owned(), false),
        ("nul\0inside".to_owned(), false),
    ] {
        let plan = planned(&launch, &prompt);
        let len = plan.args.len();
        assert_eq!(&plan.args[len - 2..len - 1], ["--"]);
        if piped {
            assert_eq!(plan.stdin, StdinPlan::PipeOnce(prompt.clone().into_bytes()));
            assert_eq!((plan.args[len - 1].as_str(), plan.prompt_arg), ("-", None));
            assert_eq!(plan.shape(), StdinShape::PipeOnce);
            assert_eq!(plan.template().unwrap().len(), len);
        } else {
            assert_eq!(plan.stdin, StdinPlan::Null);
            assert_eq!(
                (&plan.args[len - 1], plan.prompt_arg),
                (&prompt, Some(len - 1))
            );
        }
        assert_eq!(verify(&launch, &prompt, &plan), Ok(()), "{}", prompt.len());
    }
}

#[test]
fn only_a_blank_prompt_is_refused() {
    let launch = options(Freedom::ReadOnly, None);
    for blank in ["", " ", "\t\n", "\u{1c}", "\u{85}", "\u{a0}", "\u{3000}"] {
        assert_eq!(
            plan(&launch, blank),
            Err(PlanRefusal::InvalidPrompt),
            "{blank:?}"
        );
    }
    // Zero-width space is not Python whitespace.
    assert!(plan(&launch, "\u{200b}").is_ok());
}

#[test]
fn a_leading_dash_or_blank_cwd_or_model_is_refused_like_assert_safe() {
    let launch = options(Freedom::ReadOnly, None);
    let planner = CodexLaunch::default();
    for cwd in ["-x", "--", " ", ""] {
        let result = planner.plan(&request(&launch, cwd, "p"));
        assert!(matches!(result, Err(PlanRefusal::Unsafe(_))), "{cwd:?}");
    }
    for model in ["-x", "--model=x", "  ", "\t"] {
        let mut launch = options(Freedom::ReadOnly, None);
        launch.model = Some(model.into());
        assert!(
            matches!(plan(&launch, "p"), Err(PlanRefusal::Unsafe(_))),
            "{model:?}"
        );
    }
    let plan = planner
        .plan(&request(&launch, "/tmp/a b/\u{e9}", "p"))
        .unwrap();
    assert_eq!(args(&plan)[4], "/tmp/a b/\u{e9}");
}

#[test]
fn refusals_come_in_pythons_order() {
    let planner = CodexLaunch::default();
    let id = session();
    let mut launch = options(Freedom::ReadOnly, Some(true));
    launch.max_turns = TurnCap::new(3);
    launch.model = Some("-x".into());
    let ask = |session, launch: &LaunchOptions, prompt| {
        planner.plan(&LaunchRequest {
            session,
            prompt,
            cwd: CWD,
            options: launch,
        })
    };
    let session_text = PlanRefusal::Unsafe("codex mints its own session id");
    // session, then turn cap, then network, then blank prompt, then the unsafe model.
    assert_eq!(ask(Some(&id), &launch, " "), Err(session_text));
    assert_eq!(ask(None, &launch, " "), Err(PlanRefusal::Capability));
    launch.max_turns = None;
    assert_eq!(ask(None, &launch, " "), Err(PlanRefusal::Capability));
    launch.network = None;
    assert_eq!(ask(None, &launch, " "), Err(PlanRefusal::InvalidPrompt));
    assert!(matches!(
        ask(None, &launch, "p"),
        Err(PlanRefusal::Unsafe(_))
    ));
}

#[test]
fn the_two_unhonourable_network_cells_are_refused_by_plan() {
    for (freedom, network) in [(Freedom::ReadOnly, true), (Freedom::Unrestricted, false)] {
        let launch = options(freedom, Some(network));
        assert_eq!(plan(&launch, "p"), Err(PlanRefusal::Capability));
        let request = request(&launch, CWD, "p");
        let good = planned(&options(freedom, None), "p");
        assert_eq!(
            CodexLaunch::default().verify(&request, &good),
            Err(PlanRefusal::Capability)
        );
    }
}

#[test]
fn check_launch_options_follows_the_codex_record() {
    let raw = |freedom: &str, network| RawLaunchOptions {
        freedom: Some(freedom.into()),
        network,
        ..RawLaunchOptions::default()
    };
    let caps = &CODEX_CAPABILITIES;
    let turns = RawLaunchOptions {
        max_turns: Some(py_int::parse("3").unwrap()),
        ..RawLaunchOptions::default()
    };
    assert_eq!(
        check_launch_options(caps, &turns).unwrap_err().message(),
        "the codex CLI has no turn cap, so max_turns=3 cannot be honoured; omit it, or use a backend whose capabilities report supports_turn_cap"
    );
    for (freedom, network, ok) in [
        ("read_only", Some(true), false),
        ("read_only", Some(false), true),
        ("write_in_repo", Some(true), true),
        ("unrestricted", Some(false), false),
        ("unrestricted", Some(true), true),
        ("publish", Some(false), true),
    ] {
        assert_eq!(
            check_launch_options(caps, &raw(freedom, network)).is_ok(),
            ok,
            "{freedom} {network:?}"
        );
    }
    let refused = check_launch_options(caps, &raw("read_only", Some(true))).unwrap_err();
    assert!(
        refused
            .message()
            .starts_with("the codex backend cannot enable network at freedom 'read_only'")
    );
    let effort = RawLaunchOptions {
        reasoning_effort: Some("max".into()),
        ..RawLaunchOptions::default()
    };
    assert!(matches!(
        check_launch_options(caps, &effort),
        Err(CapabilityRefusal::UnknownEffort(_))
    ));
    let model = RawLaunchOptions {
        model: Some("gpt-x".into()),
        reasoning_effort: Some("xhigh".into()),
        ..RawLaunchOptions::default()
    };
    assert!(check_launch_options(caps, &model).is_ok());
}
