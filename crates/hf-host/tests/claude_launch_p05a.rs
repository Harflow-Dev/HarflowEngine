#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Rust launch disclosure, capability record and refusals against the Python reference
//! (HarflowMCP 3ce4b9d). Fixtures: tests/fixtures/claude_launch_p05a (see PROVENANCE.md there).
use hf_application::backend_launch::{BackendLaunchPlanner, check_launch_options};
use hf_application::task_launch::LiveInputCodecPort;
use hf_backends::claude::{CLAUDE_CAPABILITIES, ClaudeLaunch};
use hf_domain::{
    launch_options::{
        CapabilityRefusal, ClaudePromptPolicy, Freedom, LaunchOptions, RawLaunchOptions, StdinShape,
    },
    py_int,
    task_launch::LaunchRefusal,
    text::py_is_blank,
};
use hf_interfaces::{
    ctl::cli::parse_ctl,
    task_runtime::{
        LaunchMetadata, UNCONTROLLED_NETWORK_NOTICE, enforcement_projection, spawn_projection,
        spawn_projection_for,
    },
};

const ENFORCEMENT: &str = include_str!("fixtures/claude_launch_p05a/enforcement.txt");
const REFUSALS: &str = include_str!("fixtures/claude_launch_p05a/refusals.txt");
const ARGPARSE: &str = include_str!("fixtures/claude_launch_p05a/argparse.txt");

struct Codec;
impl LiveInputCodecPort for Codec {
    fn encode_user_line(&self, prompt: &str) -> Result<Vec<u8>, LaunchRefusal> {
        hf_interfaces::task_runtime::encode_live_message(prompt).map_err(|_| LaunchRefusal::Codec)
    }
}
fn unhex(text: &str) -> String {
    let bytes: Vec<u8> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}
fn lines(source: &'static str, tag: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let tag = tag.to_owned();
    source
        .lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .filter(move |f| f[0] == tag)
}
fn options(freedom: &str, network: &str) -> LaunchOptions {
    LaunchOptions {
        freedom: Freedom::parse(freedom).unwrap(),
        network: (network != "-").then(|| network == "true"),
        ..LaunchOptions::legacy()
    }
}

#[test]
fn enforcement_disclosure_matches_the_python_reference() {
    let planner = ClaudeLaunch::new(&Codec);
    let mut seen = 0;
    for f in lines(ENFORCEMENT, "enforcement") {
        let launch = options(f[1], f[2]);
        let disclosed = planner.enforcement("/tmp", &launch).unwrap();
        assert_eq!(
            enforcement_projection(&disclosed).to_string(),
            f[3],
            "{f:?}"
        );
        seen += 1;
    }
    assert_eq!(seen, 8);
    let notice = lines(ENFORCEMENT, "notice").next().unwrap();
    assert_eq!(UNCONTROLLED_NETWORK_NOTICE, unhex(notice[1]));
}

/// The legacy projection is a fixed document; it equals the generic path for unrestricted.
#[test]
fn legacy_projection_equals_the_unrestricted_disclosure() {
    let launch = LaunchOptions::legacy();
    let disclosed = ClaudeLaunch::new(&Codec)
        .enforcement("/tmp", &launch)
        .unwrap();
    let metadata = LaunchMetadata {
        options: launch,
        shape: StdinShape::Live,
        backend: hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
        enforcement: disclosed,
    };
    let task =
        hf_domain::task_read::TaskId::new("0123456789abcdef0123456789abcdef".into()).unwrap();
    let facts = hf_application::task_lifecycle::InitialProjectionFacts {
        task: &task,
        backend: "claude",
        repo_path: "/repo",
        session_id: Some("6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10"),
        status: "running",
        started_at: "2026-01-10T10:00:00+00:00",
        title: None,
        model: None,
        continuation_of: None,
        chain_root: None,
    };
    assert_eq!(
        spawn_projection(&facts).unwrap(),
        spawn_projection_for(&facts, Some(&metadata)).unwrap()
    );
}

fn flag(b: bool) -> String {
    if b { "true" } else { "false" }.into()
}
fn hex_list(items: &[&str]) -> String {
    items
        .iter()
        .map(|s| s.bytes().map(|b| format!("{b:02x}")).collect::<String>())
        .collect::<Vec<_>>()
        .join(",")
}
fn freedoms(items: &[Freedom]) -> String {
    items
        .iter()
        .map(|f| f.as_str())
        .collect::<Vec<_>>()
        .join(",")
}
fn booleans(
    caps: &hf_domain::backend_capabilities::BackendCapabilities,
) -> Vec<(&'static str, String)> {
    vec![
        (
            "tracks_background_tasks",
            flag(caps.tracks_background_tasks),
        ),
        ("supports_auto_continue", flag(caps.supports_auto_continue)),
        ("chooses_session_id", flag(caps.chooses_session_id)),
        ("supports_turn_cap", flag(caps.supports_turn_cap)),
        ("reports_cost_usd", flag(caps.reports_cost_usd)),
        ("os_sandbox", flag(caps.os_sandbox)),
        ("per_command_deny", flag(caps.per_command_deny)),
        (
            "supports_model_selection",
            flag(caps.supports_model_selection),
        ),
        ("supports_live_input", flag(caps.supports_live_input)),
        ("system_guidance", "first_turn_sticky".into()),
        (
            "supports_caller_approvals",
            flag(caps.supports_caller_approvals),
        ),
        (
            "live_input_message_is_turn",
            flag(caps.live_input_message_is_turn),
        ),
        ("resume_may_start_fresh", flag(caps.resume_may_start_fresh)),
    ]
}
fn effort_and_network(
    caps: &hf_domain::backend_capabilities::BackendCapabilities,
) -> Vec<(&'static str, String)> {
    let effort = &caps.reasoning_effort;
    let levels: Vec<_> = effort.levels.iter().map(|l| l.as_str()).collect();
    vec![
        (
            "reasoning_effort.accepts_parameter",
            flag(effort.accepts_parameter),
        ),
        ("reasoning_effort.levels", levels.join(",")),
        ("reasoning_effort.native_flag", effort.native_flag.into()),
        (
            "reasoning_effort.accepted_in_real_run",
            flag(effort.accepted_in_real_run),
        ),
        (
            "reasoning_effort.levels_change_behaviour",
            flag(effort.levels_change_behaviour),
        ),
        ("reasoning_effort.caveats", hex_list(effort.caveats)),
        (
            "network_control.can_enable",
            freedoms(caps.network_control.can_enable),
        ),
        (
            "network_control.can_block",
            freedoms(caps.network_control.can_block),
        ),
        (
            "network_control.caveats",
            hex_list(caps.network_control.caveats),
        ),
    ]
}

#[test]
fn capability_record_matches_the_python_reference() {
    let caps = &CLAUDE_CAPABILITIES;
    let mut expected = vec![
        ("name", caps.name.to_owned()),
        ("binary", caps.binary.to_owned()),
    ];
    expected.extend(booleans(caps));
    expected.extend(effort_and_network(caps));
    let recorded: Vec<(&str, String)> = lines(ENFORCEMENT, "capability")
        .map(|f| (f[1], f.get(2).copied().unwrap_or("").to_owned()))
        .collect();
    assert_eq!(recorded, expected);
}

#[test]
fn check_order_and_texts_match_the_python_reference() {
    let mut checked = 0;
    for f in lines(REFUSALS, "ref") {
        let prompt = unhex(f[2]);
        let raw = RawLaunchOptions {
            freedom: (f[3] != "-").then(|| unhex(f[3])),
            max_turns: (f[4] != "-").then(|| py_int::parse(f[4]).unwrap()),
            model: (f[6] != "-").then(|| unhex(f[6])),
            reasoning_effort: (f[5] != "-").then(|| unhex(f[5])),
            network: (f[7] != "-").then(|| f[7] == "true"),
        };
        let outcome = if py_is_blank(&prompt) {
            Err(CapabilityRefusal::EmptyPrompt)
        } else {
            check_launch_options(&CLAUDE_CAPABILITIES, &raw).map(|_| ())
        };
        match (outcome, f[8]) {
            (Ok(()), "ok") => {}
            (Err(error), hex) if hex != "ok" => assert_eq!(error.message(), unhex(hex), "{f:?}"),
            // P-P05-7: a cap above i64::MAX is accepted by Python and refused here.
            (Err(CapabilityRefusal::TurnCapTooLarge(_)), "ok") => {}
            (outcome, expected) => panic!("{f:?}: {outcome:?} against {expected}"),
        }
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn integer_texts_parse_as_python_does() {
    let mut checked = 0;
    for f in lines(REFUSALS, "int") {
        let text = unhex(f[1]);
        match (py_int::parse(&text), f[2]) {
            (Some(value), "ok") => {
                let sign = if value.negative { "-" } else { "" };
                assert_eq!(format!("{sign}{}", value.digits), f[3], "{text:?}");
            }
            (None, "err") => {}
            (value, expected) => panic!("{text:?}: {value:?} against {expected}"),
        }
        checked += 1;
    }
    assert!(checked > 20);
}

#[test]
fn argparse_refusals_match_the_python_reference() {
    let mut checked = 0;
    for f in lines(ARGPARSE, "argparse") {
        let argv: Vec<String> = [
            "run",
            "--backend",
            "claude",
            "--repo",
            "/tmp",
            "--prompt",
            "hi",
            f[1],
        ]
        .into_iter()
        .map(String::from)
        .chain([unhex(f[2])])
        .collect();
        let error = parse_ctl(&argv, true).unwrap_err();
        // Only the error line is compared: Python also prints its own usage text (ledger P-P05-12).
        let python = unhex(f[4]);
        assert!(
            python.ends_with(&format!("{}: error: {}\n", error.program, error.message)),
            "{python}"
        );
        assert_eq!(f[3], "2");
        checked += 1;
    }
    assert_eq!(checked, 10);
}
