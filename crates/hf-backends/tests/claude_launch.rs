#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Claude plan per shape, its UTF-8 byte boundary, prompt handling, refusals, enforcement per
//! freedom and capability values (HarflowMCP 3ce4b9d backends/claude.py).
#[path = "claude_launch_support/mod.rs"]
mod support;

use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal},
    task_launch::LiveInputCodecPort,
};
use hf_backends::claude::{CLAUDE_CAPABILITIES, ClaudeLaunch};
use hf_domain::{
    backend_capabilities::{LocalCommit, NetworkAccess, SystemGuidance},
    launch_options::{
        CapabilityRefusal, Freedom, LaunchOptions, ReasoningEffort, StdinPlan, StdinShape,
    },
    task_launch::LaunchRefusal,
};
use support::*;

const LIMIT: usize = 32 * 1024;

fn shape_of(options: &LaunchOptions, prompt: &str) -> StdinShape {
    plan_for(options, prompt).shape()
}
fn capped() -> LaunchOptions {
    options(Freedom::WriteInRepo, Some(3))
}

#[test]
fn a_capped_prompt_of_exactly_32768_bytes_stays_positional_and_one_more_byte_pipes() {
    let at_limit = "a".repeat(LIMIT);
    let over = "a".repeat(LIMIT + 1);
    assert_eq!(shape_of(&capped(), &at_limit), StdinShape::Positional);
    assert_eq!(shape_of(&capped(), &over), StdinShape::PipeOnce);
}

#[test]
fn the_boundary_counts_utf8_bytes_not_characters() {
    // 16384 two-byte characters are exactly 32768 bytes; one more ASCII byte tips it over.
    let exact = "\u{e9}".repeat(LIMIT / 2);
    assert_eq!((exact.len(), exact.chars().count()), (LIMIT, LIMIT / 2));
    assert_eq!(shape_of(&capped(), &exact), StdinShape::Positional);
    assert_eq!(
        shape_of(&capped(), &format!("{exact}x")),
        StdinShape::PipeOnce
    );
    // A multibyte character straddling the limit: 32767 characters but 32769 bytes.
    let straddle = format!("{}\u{e9}", "a".repeat(LIMIT - 1));
    assert_eq!(
        (straddle.len(), straddle.chars().count()),
        (LIMIT + 1, LIMIT)
    );
    assert_eq!(shape_of(&capped(), &straddle), StdinShape::PipeOnce);
    // The same character ending exactly on the limit is still positional.
    let fits = format!("{}\u{e9}", "a".repeat(LIMIT - 2));
    assert_eq!(fits.len(), LIMIT);
    assert_eq!(shape_of(&capped(), &fits), StdinShape::Positional);
    // Three- and four-byte characters.
    let wide = format!("{}\u{65e5}", "a".repeat(LIMIT - 2));
    assert_eq!(shape_of(&capped(), &wide), StdinShape::PipeOnce);
    let emoji = format!("{}\u{1f600}", "a".repeat(LIMIT - 4));
    assert_eq!(emoji.len(), LIMIT);
    assert_eq!(shape_of(&capped(), &emoji), StdinShape::Positional);
}

#[test]
fn the_boundary_never_applies_to_uncapped_runs() {
    let big = "a".repeat(LIMIT * 4);
    assert_eq!(
        shape_of(&options(Freedom::Publish, None), &big),
        StdinShape::Live
    );
}

#[test]
fn the_three_shapes_carry_the_exact_tail_and_stdin() {
    let positional = plan_for(&capped(), "do it");
    assert_eq!(positional.stdin, StdinPlan::Null);
    assert_eq!(
        &positional.args[positional.args.len() - 4..],
        ["--session-id", SESSION, "--", "do it"]
    );
    assert_eq!(value_of(&positional.args, "--max-turns"), Some("3"));
    assert_eq!(value_of(&positional.args, "--input-format"), None);

    let long = "b".repeat(LIMIT + 1);
    let piped = plan_for(&capped(), &long);
    assert_eq!(piped.stdin, StdinPlan::PipeOnce(long.clone().into_bytes()));
    assert_eq!(
        &piped.args[piped.args.len() - 4..],
        ["--input-format", "text", "--session-id", SESSION]
    );
    assert!(!piped.args.contains(&"--".to_owned()) && !piped.args.contains(&long));

    let live = plan_for(&options(Freedom::WriteInRepo, None), "do it");
    assert_eq!(
        live.stdin,
        StdinPlan::Live(LineCodec.encode_user_line("do it").unwrap())
    );
    assert_eq!(
        &live.args[live.args.len() - 4..],
        ["--input-format", "stream-json", "--session-id", SESSION]
    );
    assert_eq!(value_of(&live.args, "--max-turns"), None);
    assert!(live.env.is_empty() && piped.env.is_empty() && positional.env.is_empty());
}

#[test]
fn prompts_that_look_like_options_stay_after_the_separator() {
    for prompt in [
        "--dangerously-skip-permissions",
        "--",
        "-p",
        "--help",
        "-",
        "--model x",
    ] {
        let options = capped();
        let plan = plan_for(&options, prompt);
        let at = index_of(&plan.args, "--");
        assert_eq!(&plan.args[at..], ["--", prompt], "{prompt}");
        assert_eq!(
            plan.args
                .iter()
                .filter(|a| *a == "--dangerously-skip-permissions")
                .count(),
            usize::from(prompt == "--dangerously-skip-permissions")
        );
        let session = session();
        let request = LaunchRequest {
            session: Some(&session),
            prompt,
            cwd: "/tmp",
            options: &options,
        };
        assert_eq!(
            ClaudeLaunch::new(&LineCodec).verify(&request, &plan),
            Ok(()),
            "{prompt}"
        );
    }
}

#[test]
fn an_option_like_prompt_in_the_other_shapes_never_reaches_argv() {
    let prompt = "--dangerously-skip-permissions";
    let live = plan_for(&options(Freedom::ReadOnly, None), prompt);
    assert!(!live.args.iter().any(|a| a == prompt));
    let piped = plan_for(&capped(), &format!("{prompt}{}", "x".repeat(LIMIT)));
    assert!(!piped.args.iter().any(|a| a.contains(prompt)));
}

#[test]
fn an_empty_model_adds_no_flag_and_a_model_adds_one_pair() {
    let mut with = options(Freedom::Publish, None);
    with.model = Some(String::new());
    assert_eq!(value_of(&plan_for(&with, "p").args, "--model"), None);
    assert!(!plan_for(&with, "p").args.iter().any(|a| a.is_empty()));
    with.model = Some("sonnet".into());
    assert_eq!(
        value_of(&plan_for(&with, "p").args, "--model"),
        Some("sonnet")
    );
    with.reasoning_effort = Some(ReasoningEffort::Xhigh);
    assert_eq!(
        value_of(&plan_for(&with, "p").args, "--effort"),
        Some("xhigh")
    );
}

#[test]
fn argv_carries_the_freedom_specific_permission_mode_and_tool_lists() {
    for (freedom, mode, deny, allow) in [
        (Freedom::ReadOnly, "plan", true, false),
        (Freedom::WriteInRepo, "acceptEdits", true, false),
        (Freedom::Publish, "acceptEdits", false, true),
        (Freedom::Unrestricted, "bypassPermissions", false, false),
    ] {
        let args = plan_for(&options(freedom, None), "p").args;
        assert_eq!(value_of(&args, "--permission-mode"), Some(mode));
        assert_eq!(
            value_of(&args, "--disallowedTools").is_some(),
            deny,
            "{freedom:?}"
        );
        assert_eq!(
            value_of(&args, "--allowedTools").is_some(),
            allow,
            "{freedom:?}"
        );
        assert_eq!(args[0], "-p");
    }
}

fn plan_error(prompt: &str, session_given: bool, options: &LaunchOptions) -> PlanRefusal {
    let session = session();
    let request = LaunchRequest {
        session: session_given.then_some(&session),
        prompt,
        cwd: "/tmp",
        options,
    };
    ClaudeLaunch::new(&LineCodec).plan(&request).unwrap_err()
}

#[test]
fn planning_refuses_blank_prompts_a_missing_session_and_network_false() {
    let live = options(Freedom::WriteInRepo, None);
    for blank in ["", " ", "\n\t", "\u{1c}\u{1f}", "\u{3000}"] {
        assert_eq!(
            plan_error(blank, true, &live),
            PlanRefusal::InvalidPrompt,
            "{blank:?}"
        );
        assert_eq!(
            plan_error(blank, true, &capped()),
            PlanRefusal::InvalidPrompt,
            "{blank:?}"
        );
    }
    assert!(matches!(
        plan_error("p", false, &live),
        PlanRefusal::Unsafe(_)
    ));
    let no_network = LaunchOptions {
        network: Some(false),
        ..live
    };
    assert_eq!(plan_error("p", true, &no_network), PlanRefusal::Capability);
}

struct Codec(Result<Vec<u8>, LaunchRefusal>);
impl LiveInputCodecPort for Codec {
    fn encode_user_line(&self, _: &str) -> Result<Vec<u8>, LaunchRefusal> {
        self.0.clone()
    }
}

#[test]
fn a_live_line_that_is_not_one_clean_line_is_a_codec_refusal() {
    let session = session();
    let live = options(Freedom::WriteInRepo, None);
    let request = LaunchRequest {
        session: Some(&session),
        prompt: "p",
        cwd: "/tmp",
        options: &live,
    };
    for result in [
        Err(LaunchRefusal::InvalidPrompt),
        Ok(Vec::new()),
        Ok(b"no newline".to_vec()),
        Ok(b"two\nlines\n".to_vec()),
        Ok(b"nul\0\n".to_vec()),
        Ok(b"\n\n".to_vec()),
    ] {
        let codec = Codec(result.clone());
        let planner = ClaudeLaunch::new(&codec);
        assert_eq!(
            planner.plan(&request),
            Err(PlanRefusal::Codec),
            "{result:?}"
        );
    }
    let codec = Codec(Ok(b"{}\n".to_vec()));
    let good = ClaudeLaunch::new(&codec);
    assert_eq!(
        good.plan(&request).unwrap().stdin,
        StdinPlan::Live(b"{}\n".to_vec())
    );
}

#[test]
fn enforcement_per_freedom_discloses_commit_publish_and_network_facts() {
    let planner = ClaudeLaunch::new(&LineCodec);
    for (freedom, denied, commit, publish, mechanism) in [
        (
            Freedom::ReadOnly,
            true,
            LocalCommit::Denied,
            false,
            "claude --permission-mode plan + deny patterns (Bash(git commit:*),Bash(git push:*))",
        ),
        (
            Freedom::WriteInRepo,
            true,
            LocalCommit::Denied,
            false,
            "claude --permission-mode acceptEdits + deny patterns (Bash(git commit:*),Bash(git push:*))",
        ),
        (
            Freedom::Publish,
            false,
            LocalCommit::Allowed,
            true,
            "claude --permission-mode acceptEdits + allow-list (Bash(git commit:*),Bash(git push:*),Bash(gh pr create:*),Bash(gh pr edit:*),Bash(gh pr view:*),Bash(gh pr comment:*),Bash(gh pr review:*),Bash(gh pr checks:*),Bash(gh pr diff:*),Bash(gh pr list:*),Bash(gh repo view:*)), no deny patterns",
        ),
        (
            Freedom::Unrestricted,
            false,
            LocalCommit::Allowed,
            true,
            "claude --permission-mode bypassPermissions, no deny patterns",
        ),
    ] {
        let e = planner
            .enforcement("/repo", &options(freedom, None))
            .unwrap();
        assert_eq!(e.freedom, freedom);
        assert_eq!(e.mechanism, mechanism);
        assert_eq!(e.direct_commit_commands_denied, denied, "{freedom:?}");
        assert_eq!(e.local_commit, commit, "{freedom:?}");
        assert_eq!(e.publish_attempts_allowed, publish, "{freedom:?}");
        assert_eq!(e.network_access, NetworkAccess::NotControlled);
        assert!(!e.os_enforced && !e.writes_confined && !e.commit_push_blocked);
        assert!(e.writable_roots.is_empty());
        // The no-sandbox caveat is always first; deny freedoms add the evasion caveat second.
        assert!(e.caveats[0].starts_with("no OS sandbox"));
        assert_eq!(e.caveats.len(), 3, "{freedom:?}");
        assert_eq!(
            e.caveats[1].starts_with("the commit/push deny patterns"),
            denied,
            "{freedom:?}"
        );
    }
}

#[test]
fn enforcement_checks_the_network_request_first_and_ignores_the_repo() {
    let planner = ClaudeLaunch::new(&LineCodec);
    let refused = LaunchOptions {
        network: Some(false),
        ..options(Freedom::Publish, None)
    };
    assert_eq!(
        planner.enforcement("/repo", &refused),
        Err(CapabilityRefusal::NetworkNoBarrier { backend: "claude" })
    );
    let enabled = LaunchOptions {
        network: Some(true),
        ..options(Freedom::Publish, None)
    };
    let a = planner.enforcement("/one", &enabled).unwrap();
    assert_eq!(a, planner.enforcement("/two/other", &enabled).unwrap());
    assert_eq!(a.network_access, NetworkAccess::NotControlled);
}

#[test]
fn the_capability_record_has_the_claude_values() {
    let c = &CLAUDE_CAPABILITIES;
    assert_eq!((c.name, c.binary), ("claude", "claude"));
    assert!(c.supports_turn_cap && c.supports_model_selection && c.chooses_session_id);
    assert!(c.supports_live_input && c.reports_cost_usd && c.per_command_deny);
    assert!(!c.os_sandbox && !c.live_input_message_is_turn && !c.resume_may_start_fresh);
    assert_eq!(c.system_guidance, Some(SystemGuidance::FirstTurnSticky));
    assert!(c.reasoning_effort.accepts_parameter && c.reasoning_effort.accepted_in_real_run);
    assert_eq!(c.reasoning_effort.levels, ReasoningEffort::ALL);
    assert_eq!(c.reasoning_effort.native_flag, "--effort");
    assert_eq!(c.network_control.can_enable, Freedom::ALL);
    assert!(c.network_control.can_block.is_empty());
    assert_eq!(
        ClaudeLaunch::new(&LineCodec).capabilities(),
        &CLAUDE_CAPABILITIES
    );
}
