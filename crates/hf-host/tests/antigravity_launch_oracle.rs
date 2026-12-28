#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "../../hf-backends/tests/launch_oracle_support/mod.rs"]
mod oracle;

use hf_application::backend_launch::{
    BackendLaunchPlanner, LaunchRequest, PlanRefusal, check_launch_options,
};
use hf_backends::antigravity::{ANTIGRAVITY_CAPABILITIES, AntigravityLaunch};
use hf_domain::{
    launch_options::{
        CapabilityRefusal, Freedom, LaunchOptions, LaunchPlan, RawLaunchOptions, ReasoningEffort,
        StdinPlan, TurnCap,
    },
    py_int,
    task_launch::CliSessionId,
};
use hf_interfaces::antigravity_input::AntigravityLineCodec;
use oracle::*;

fn planner() -> AntigravityLaunch<'static> {
    AntigravityLaunch::new(&AntigravityLineCodec)
}

const CASES: &str = include_str!("fixtures/antigravity_launch_p25a/cases.txt");
const VERDICTS: &str = include_str!("fixtures/antigravity_launch_p25a/verdicts.txt");
const ENFORCEMENT: &str = include_str!("fixtures/antigravity_launch_p25a/enforcement.txt");

fn plan(
    request: &LaunchRequest<'_>,
    shape: &str,
    session: &str,
) -> Result<LaunchPlan, PlanRefusal> {
    match shape {
        "start" => planner().plan(request),
        "resume" => planner().plan_resume(request, session),
        _ => panic!("unexpected shape {shape}"),
    }
}

fn verify(
    request: &LaunchRequest<'_>,
    shape: &str,
    session: &str,
    plan: &LaunchPlan,
) -> Result<(), PlanRefusal> {
    match shape {
        "start" => planner().verify(request, plan),
        "resume" => planner().verify_resume(request, session, plan),
        _ => panic!("unexpected shape {shape}"),
    }
}

fn turn_cap(field: &str) -> Option<TurnCap> {
    (field != "-").then(|| TurnCap::new(field.parse().unwrap()).unwrap())
}

fn compare_case(f: &[&str], request: &LaunchRequest<'_>, session: &str) {
    let id = f[0];
    let actual = plan(request, f[7], session);
    if f[10] == "err" {
        let message = hex_text(f[12]);
        // `d-` rows skip the Python gate, where a turn cap fails later and for another reason.
        if f[9] != "-"
            && id.starts_with("d-")
            && request.session.is_none()
            && (f[7] != "resume" || !session.is_empty())
        {
            assert_eq!(actual, Err(PlanRefusal::Capability), "{id}");
            return;
        }
        let expected = match f[11] {
            "UnsafeInvocationError" => {
                assert!(
                    matches!(actual, Err(PlanRefusal::Unsafe(_))),
                    "{id}: {actual:?}"
                );
                return;
            }
            "ValueError" if message.starts_with("prompt must be") => PlanRefusal::InvalidPrompt,
            "ValueError" if f[7] == "start" => {
                PlanRefusal::Unsafe("antigravity mints its own conversation id")
            }
            "ValueError" => PlanRefusal::Unsafe(
                "resuming antigravity needs the conversation id its first run reported",
            ),
            "UnsupportedCapability" => PlanRefusal::Capability,
            kind => panic!("{id}: unexpected error {kind}: {message}"),
        };
        assert_eq!(actual, Err(expected), "{id}: {message}");
        return;
    }
    assert_eq!(f[10], "ok", "{id}");
    let actual = actual.expect(id);
    let bytes = initial(f[13], request.prompt);
    let stdin = match (f[11], bytes) {
        ("pipe", Some(bytes)) => StdinPlan::Live(bytes),
        other => panic!("{id}: unexpected stdin {other:?}"),
    };
    assert_eq!(actual.args, args(f[12], request.prompt), "{id}");
    assert_eq!(actual.stdin, stdin, "{id}");
    assert_eq!(actual.prompt_arg, None, "{id}");
    assert_eq!(actual.env, env(f[14]), "{id}");
    verify(request, f[7], session, &actual).expect(id);
}

fn compare_gate(
    f: &[&str],
    checked: Result<LaunchOptions, CapabilityRefusal>,
    text: &str,
    cwd: &str,
    session: &str,
) {
    let id = f[0];
    let message = hex_text(f[11]);
    if message == "prompt must be a non-empty string" {
        // Python validates the prompt before the option gate.
        let options = checked.expect(id);
        let request = LaunchRequest {
            session: None,
            prompt: text,
            cwd,
            options: &options,
        };
        assert_eq!(
            plan(&request, f[7], session),
            Err(PlanRefusal::InvalidPrompt),
            "{id}"
        );
    } else {
        assert_eq!(checked.expect_err(id).message(), message, "{id}");
    }
}

#[test]
fn planner_matches_python_cases() {
    let sentinel = CliSessionId::new("6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10".into()).unwrap();
    let (mut count, mut empty_cwd) = (0, 0);
    for line in CASES.lines() {
        count += 1;
        let f: Vec<_> = line.split('\t').collect();
        let id = f[0];
        let text = prompt(f[6]);
        let cwd = hex_text(f[5]);
        let session = optional_hex(f[8]);
        let raw = RawLaunchOptions {
            freedom: Some(f[1].into()),
            network: network(f[2]),
            model: optional_hex(f[3]),
            reasoning_effort: optional_hex(f[4]),
            max_turns: (f[9] != "-").then(|| py_int::parse(f[9]).unwrap()),
        };
        let options = if id.starts_with("d-") {
            LaunchOptions {
                freedom: Freedom::parse(f[1]).unwrap(),
                network: raw.network,
                model: raw.model,
                reasoning_effort: raw
                    .reasoning_effort
                    .as_deref()
                    .map(|e| ReasoningEffort::parse(e).unwrap()),
                max_turns: turn_cap(f[9]),
            }
        } else {
            let checked = check_launch_options(&ANTIGRAVITY_CAPABILITIES, &raw);
            if f[10] == "gate" {
                compare_gate(
                    &f,
                    checked,
                    &text,
                    &cwd,
                    session.as_deref().unwrap_or_default(),
                );
                continue;
            }
            checked.expect(id)
        };
        let request = LaunchRequest {
            // The fixture's arbitrary start session represents presence only.
            session: (f[7] == "start" && session.is_some()).then_some(&sentinel),
            prompt: &text,
            cwd: &cwd,
            options: &options,
        };
        let session = session.as_deref().unwrap_or_default();
        if cwd.is_empty() && f[10] == "ok" {
            assert!(
                matches!(plan(&request, f[7], session), Err(PlanRefusal::Unsafe(_))),
                "{id}"
            );
            empty_cwd += 1;
        } else {
            compare_case(&f, &request, session);
        }
    }
    assert_eq!(count, 583);
    assert!(empty_cwd > 0);
}

#[test]
fn verifier_matches_python_refusals_and_requires_canonical_plans() {
    let (mut rows, mut accepted, mut stricter) = (0, 0, 0);
    for line in VERDICTS.lines() {
        rows += 1;
        let f: Vec<_> = line.split('\t').collect();
        let id = f[0];
        let text = prompt(f[6]);
        let session = optional_hex(f[5]).unwrap_or_default();
        let options = LaunchOptions {
            freedom: Freedom::parse(f[1]).unwrap(),
            model: optional_hex(f[2]),
            reasoning_effort: optional_hex(f[3]).map(|e| ReasoningEffort::parse(&e).unwrap()),
            ..LaunchOptions::legacy()
        };
        let request = LaunchRequest {
            session: None,
            prompt: &text,
            cwd: "/tmp/repo",
            options: &options,
        };
        let bytes = initial(f[8], &text);
        let python_ok = f[11] == "ok";
        assert!(python_ok || f[11].starts_with("err:"), "{id}");
        let stdin = match f[7] {
            "devnull" => StdinPlan::Null,
            "pipe" => StdinPlan::Live(bytes.unwrap_or_default()),
            "pipe_once" => StdinPlan::PipeOnce(bytes.unwrap_or_default()),
            mode => panic!("{id}: unexpected stdin {mode}"),
        };
        let candidate = LaunchPlan {
            args: args(f[10], &text),
            stdin,
            env: env(f[9]),
            prompt_arg: None,
        };
        let canonical = plan(&request, f[4], &session).expect(id);
        let rust_ok = verify(&request, f[4], &session, &candidate).is_ok();
        assert!(python_ok || !rust_ok, "{id}: accepted a Python refusal");
        assert_eq!(rust_ok, candidate == canonical, "{id}");
        accepted += usize::from(rust_ok);
        stricter += usize::from(python_ok && !rust_ok);
    }
    assert_eq!(rows, 2070);
    assert!(accepted >= 12 && stricter > 0);
}

const PYTHON_DENIAL: &str = "a headless denial ends the run as status SUCCESS at exit 0 — harflow_mcp reports completed with a warning naming what was denied (vibe's policy). The tool step itself still reads DONE; only result.denied_actions says so, so the warning is often the only signal";
const PYTHON_EFFORT: &str = "agy itself refuses a level it does not know before any model call (exit 1, `invalid --effort \"xhigh\"`), which is why xhigh is outside this backend's vocabulary";

fn compare_caveats(actual: &[impl AsRef<str>], python: &[String], changed: &str, id: &str) {
    assert_eq!(actual.len(), python.len(), "{id}");
    let mut used = 0;
    for (actual, python) in actual.iter().zip(python) {
        let actual = actual.as_ref();
        if python == changed {
            used += 1;
            assert_ne!(actual, python, "{id}");
            for version in ["1.2.14", "1.6.4"] {
                assert!(actual.contains(version), "{id}: {actual}");
            }
            let details = if changed == PYTHON_DENIAL {
                ["DONE", "ERROR"]
            } else {
                ["xhigh", "help"]
            };
            for detail in details {
                assert!(actual.contains(detail), "{id}: {actual}");
            }
            if changed == PYTHON_DENIAL {
                assert!(
                    actual.starts_with(python.split_once(". The tool step").unwrap().0),
                    "{id}"
                );
            }
        } else {
            assert_eq!(actual, python, "{id}");
        }
    }
    assert_eq!(used, 1, "{id}: expected one listed caveat");
}

fn enforcement_row(f: &[&str]) {
    let options = LaunchOptions {
        freedom: Freedom::parse(f[1]).unwrap(),
        network: network(f[2]),
        ..LaunchOptions::legacy()
    };
    let id = f[1..3].join(" ");
    let result = planner().enforcement("/tmp/repo", &options);
    if f[3] == "err" {
        assert_eq!(f[4], "UnsupportedCapability", "{id}");
        assert_eq!(result.expect_err(&id).message(), hex_text(f[5]), "{id}");
        return;
    }
    assert_eq!(f[3], "ok", "{id}");
    let e = result.expect(&id);
    assert_eq!(e.freedom.as_str(), f[1], "{id}");
    assert_eq!(e.mechanism, hex_text(f[4]), "{id}");
    assert_eq!(e.os_enforced, f[5].parse::<bool>().unwrap(), "{id}");
    assert_eq!(e.writes_confined, f[6].parse::<bool>().unwrap(), "{id}");
    assert_eq!(e.writable_roots, hex_list(f[7]), "{id}");
    assert_eq!(e.commit_push_blocked, f[8].parse::<bool>().unwrap(), "{id}");
    assert_eq!(
        e.direct_commit_commands_denied,
        f[9].parse::<bool>().unwrap(),
        "{id}"
    );
    assert_eq!(e.local_commit.as_str(), f[10], "{id}");
    assert_eq!(
        e.publish_attempts_allowed,
        f[11].parse::<bool>().unwrap(),
        "{id}"
    );
    assert_eq!(e.network_access.as_str(), f[12], "{id}");
    compare_caveats(&e.caveats, &hex_list(f[13]), PYTHON_DENIAL, &id);
}

#[test]
fn enforcement_and_capabilities_match_python() {
    let caps = &ANTIGRAVITY_CAPABILITIES;
    let (effort, control) = (&caps.reasoning_effort, &caps.network_control);
    let flag = |v: bool| if v { "true" } else { "false" }.to_owned();
    let freedoms = |l: &[hf_domain::launch_options::Freedom]| {
        l.iter().map(|f| f.as_str()).collect::<Vec<_>>().join(",")
    };
    let hexed = |l: &[&str]| l.iter().map(|c| (*c).to_owned()).collect::<Vec<String>>();
    let mut seen = 0;
    let mut enforced = 0;
    for line in ENFORCEMENT.lines() {
        let f: Vec<_> = line.split('\t').collect();
        match f[0] {
            "enforcement" => {
                enforcement_row(&f);
                enforced += 1;
                continue;
            }
            "capability" => {}
            other => panic!("unknown record {other}"),
        }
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
            "system_guidance" => {
                assert_eq!(caps.system_guidance, None);
                "none".to_owned()
            }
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
            "reasoning_effort.caveats" => {
                compare_caveats(effort.caveats, &hex_list(value), PYTHON_EFFORT, key);
                seen += 1;
                continue;
            }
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
    assert_eq!(enforced, 12);
    assert_eq!(planner().capabilities(), caps);
}
