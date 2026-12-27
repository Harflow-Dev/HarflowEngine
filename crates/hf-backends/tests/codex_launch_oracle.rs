#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Rust Codex planner against the Python reference (HarflowMCP 3ce4b9d), case by case:
//! the ctl gate and builder matrix, builder-only precedence, enforcement and the capability record.
//! Fixtures: tests/fixtures/codex_launch_p23b (see PROVENANCE.md there).
#[path = "codex_oracle_support/mod.rs"]
mod oracle;

use hf_application::backend_launch::{
    BackendLaunchPlanner, LaunchRequest, PlanRefusal, check_launch_options,
};
use hf_backends::codex::{CODEX_CAPABILITIES, CodexLaunch};
use hf_domain::{
    launch_options::{LaunchOptions, RawLaunchOptions, ReasoningEffort},
    py_int,
    task_launch::CliSessionId,
    text::py_is_blank,
};
use oracle::*;

const CASES: &str = include_str!("fixtures/codex_launch_p23b/cases.txt");
const DIRECT: &str = include_str!("fixtures/codex_launch_p23b/direct.txt");
const ENFORCEMENT: &str = include_str!("fixtures/codex_launch_p23b/enforcement.txt");
const SESSION: &str = "6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10";

fn fields(line: &str) -> Vec<&str> {
    line.split('\t').collect()
}

/// Compares the planner's answer with Python's `ok` / `build_err` outcome (fields from index 9).
fn compare_outcome(id: &str, f: &[&str], request: &LaunchRequest<'_>) {
    let planner = CodexLaunch::default();
    let planned = planner.plan(request);
    if f[9] == "build_err" {
        let message = hex_text(f[11]);
        let want = expected_refusal(f[10], &message);
        let got = planned.expect_err(id);
        assert!(
            same_class(&got, &want),
            "{id}: {got:?} vs {want:?} ({message})"
        );
        return;
    }
    assert_eq!(f[9], "ok", "{id}");
    let plan = planned.expect(id);
    planner.verify(request, &plan).expect(id);
    let text = request.prompt;
    assert_eq!(plan.shape().token(), f[10], "{id}");
    assert_eq!(plan.args, args(f[11], text), "{id}");
    let initial = match f[12] {
        "-" => None,
        "@prompt" => Some(text.as_bytes().to_vec()),
        hex => Some(unhex(hex)),
    };
    assert_eq!(
        stdin_bytes(&plan.stdin).map(<[u8]>::to_vec),
        initial,
        "{id}"
    );
    assert!(plan.env.is_empty(), "{id}");
}

#[test]
fn rust_plans_match_the_python_reference() {
    let mut compared = 0;
    for line in CASES.lines() {
        let f = fields(line);
        let id = f[0];
        let text = prompt(f[6]);
        let cwd = hex_text(f[5]);
        let raw = RawLaunchOptions {
            freedom: Some(f[1].into()),
            max_turns: (f[8] != "-").then(|| py_int::parse(f[8]).unwrap()),
            model: optional_hex(f[3]),
            reasoning_effort: optional_hex(f[4]),
            network: network(f[2]),
        };
        let checked = check_launch_options(&CODEX_CAPABILITIES, &raw);
        if f[9] == "ctl_err" {
            let message = hex_text(f[10]);
            if message == "prompt must be a non-empty string" {
                assert!(py_is_blank(&text), "{id}");
                let options = checked.expect(id);
                let request = LaunchRequest {
                    session: None,
                    prompt: &text,
                    cwd: &cwd,
                    options: &options,
                };
                assert_eq!(
                    CodexLaunch::default().plan(&request),
                    Err(PlanRefusal::InvalidPrompt),
                    "{id}"
                );
            } else {
                assert_eq!(checked.expect_err(id).message(), message, "{id}");
            }
            compared += 1;
            continue;
        }
        let options = checked.expect(id);
        let request = LaunchRequest {
            session: None,
            prompt: &text,
            cwd: &cwd,
            options: &options,
        };
        if cwd.is_empty() {
            // P-P23-8: Python's `Path("")` is `.`; Rust takes the cwd verbatim, and a blank one has no directory.
            assert!(
                matches!(
                    CodexLaunch::default().plan(&request),
                    Err(PlanRefusal::Unsafe(_))
                ),
                "{id}"
            );
        } else {
            compare_outcome(id, &f, &request);
        }
        compared += 1;
    }
    assert!(compared > 600, "{compared}");
}

#[test]
fn builder_refusals_come_in_the_same_order_as_python() {
    let session = CliSessionId::new(SESSION.into()).unwrap();
    let mut compared = 0;
    for line in DIRECT.lines() {
        let f = fields(line);
        let text = prompt(f[6]);
        let cwd = hex_text(f[5]);
        let options = LaunchOptions {
            max_turns: turn_cap(f[8]),
            reasoning_effort: None,
            ..launch_options(&f)
        };
        let request = LaunchRequest {
            session: (f[7] != "-").then_some(&session),
            prompt: &text,
            cwd: &cwd,
            options: &options,
        };
        compare_outcome(f[0], &f, &request);
        compared += 1;
    }
    assert!(compared > 300, "{compared}");
}

fn enforcement_row(f: &[&str]) {
    let roots = hex_list(f[4]);
    let planner = CodexLaunch::new(roots);
    let options = LaunchOptions {
        network: network(f[3]),
        ..launch_options(&["", f[2], f[3], "-", "-"])
    };
    let got = planner.enforcement("/tmp/repo", &options);
    let id = f[1..4].join(" ");
    if f[5] == "err" {
        assert_eq!(got.unwrap_err().message(), hex_text(f[7]), "{id}");
        return;
    }
    let e = got.expect(&id);
    assert_eq!(e.mechanism, hex_text(f[6]), "{id}");
    assert_eq!(
        (e.os_enforced, e.writes_confined),
        (f[7] == "true", f[8] == "true"),
        "{id}"
    );
    assert_eq!(e.writable_roots, hex_list(f[9]), "{id}");
    assert_eq!(
        (e.commit_push_blocked, e.direct_commit_commands_denied),
        (f[10] == "true", f[11] == "true"),
        "{id}"
    );
    assert_eq!(e.local_commit.as_str(), f[12], "{id}");
    assert_eq!(
        (e.publish_attempts_allowed, e.network_access.as_str()),
        (f[13] == "true", f[14]),
        "{id}"
    );
    assert_eq!(e.caveats, hex_list(f[15]), "{id}");
    // The read-only note is appended by the projection, not by the record.
    assert_eq!(f[16] != "-", f[2] == "read_only", "{id}");
}

#[test]
fn enforcement_matches_python_for_every_cell_and_config() {
    let mut compared = 0;
    for line in ENFORCEMENT
        .lines()
        .filter(|l| l.starts_with("enforcement\t"))
    {
        enforcement_row(&fields(line));
        compared += 1;
    }
    assert_eq!(compared, 6 * 4 * 3);
}

#[test]
fn the_capability_record_matches_the_python_dump() {
    let caps = &CODEX_CAPABILITIES;
    let (effort, control) = (&caps.reasoning_effort, &caps.network_control);
    let flag = |v: bool| if v { "true" } else { "false" }.to_owned();
    let freedoms = |l: &[hf_domain::launch_options::Freedom]| {
        l.iter().map(|f| f.as_str()).collect::<Vec<_>>().join(",")
    };
    let hexed = |l: &[&str]| l.iter().map(|c| (*c).to_owned()).collect::<Vec<String>>();
    let mut seen = 0;
    for line in ENFORCEMENT
        .lines()
        .filter(|l| l.starts_with("capability\t"))
    {
        let f = fields(line);
        let (key, value) = (f[1], f[2]);
        let mine = match key {
            "name" => caps.name.to_owned(),
            "binary" => caps.binary.to_owned(),
            "tracks_background_tasks" => flag(caps.tracks_background_tasks),
            "supports_auto_continue" => flag(caps.supports_auto_continue),
            "chooses_session_id" => flag(caps.chooses_session_id),
            "supports_turn_cap" => flag(caps.supports_turn_cap),
            "reports_cost_usd" => flag(caps.reports_cost_usd),
            "os_sandbox" => flag(caps.os_sandbox),
            "per_command_deny" => flag(caps.per_command_deny),
            "supports_model_selection" => flag(caps.supports_model_selection),
            "supports_live_input" => flag(caps.supports_live_input),
            "system_guidance" => "first_turn_sticky".to_owned(),
            "supports_caller_approvals" => flag(caps.supports_caller_approvals),
            "live_input_message_is_turn" => flag(caps.live_input_message_is_turn),
            "resume_may_start_fresh" => flag(caps.resume_may_start_fresh),
            "reasoning_effort.accepts_parameter" => flag(effort.accepts_parameter),
            "reasoning_effort.levels" => effort
                .levels
                .iter()
                .map(|e| e.as_str())
                .collect::<Vec<_>>()
                .join(","),
            "reasoning_effort.native_flag" => effort.native_flag.to_owned(),
            "reasoning_effort.accepted_in_real_run" => flag(effort.accepted_in_real_run),
            "reasoning_effort.levels_change_behaviour" => flag(effort.levels_change_behaviour),
            "reasoning_effort.caveats" => hexed(effort.caveats).join("\u{0}"),
            "network_control.can_enable" => freedoms(control.can_enable),
            "network_control.can_block" => freedoms(control.can_block),
            "network_control.caveats" => hexed(control.caveats).join("\u{0}"),
            other => panic!("unknown capability {other}"),
        };
        let theirs = if key.ends_with("caveats") {
            hex_list(value).join("\u{0}")
        } else {
            value.to_owned()
        };
        assert_eq!(mine, theirs, "{key}");
        seen += 1;
    }
    assert_eq!(seen, 24);
    assert_eq!(effort.levels, &ReasoningEffort::ALL);
}
