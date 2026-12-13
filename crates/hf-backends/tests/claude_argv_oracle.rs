#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The Rust Claude plan against the Python reference argv (HarflowMCP 3ce4b9d), case by case.
//! Fixture: tests/fixtures/claude_argv_p05a/cases.txt (see PROVENANCE.md there).
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, check_launch_options},
    task_launch::LiveInputCodecPort,
};
use hf_backends::claude::{CLAUDE_CAPABILITIES, ClaudeLaunch};
use hf_domain::{
    launch_options::{RawLaunchOptions, StdinPlan},
    py_int,
    task_launch::{CliSessionId, LaunchRefusal},
};

const CASES: &str = include_str!("fixtures/claude_argv_p05a/cases.txt");
const SESSION: &str = "6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10";

/// Python `encode_live_message`: `json.dumps(line, ensure_ascii=False) + "\n"`.
struct PythonCodec;
impl LiveInputCodecPort for PythonCodec {
    fn encode_user_line(&self, prompt: &str) -> Result<Vec<u8>, LaunchRefusal> {
        let mut text = String::new();
        for c in prompt.chars() {
            match c {
                '"' => text.push_str("\\\""),
                '\\' => text.push_str("\\\\"),
                '\n' => text.push_str("\\n"),
                '\r' => text.push_str("\\r"),
                '\t' => text.push_str("\\t"),
                '\u{8}' => text.push_str("\\b"),
                '\u{c}' => text.push_str("\\f"),
                c if (c as u32) < 0x20 => text.push_str(&format!("\\u{:04x}", c as u32)),
                c => text.push(c),
            }
        }
        Ok(format!("{{\"type\": \"user\", \"message\": {{\"role\": \"user\", \"content\": [{{\"type\": \"text\", \"text\": \"{text}\"}}]}}}}\n").into_bytes())
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}
fn hex_text(text: &str) -> String {
    String::from_utf8(unhex(text)).unwrap()
}
fn prompt(field: &str) -> String {
    let mut parts = field.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("h"), Some(hex), None) => hex_text(hex),
        (Some("r"), Some(unit), Some(count)) => hex_text(unit).repeat(count.parse().unwrap()),
        _ => panic!("prompt field {field}"),
    }
}
fn optional(field: &str) -> Option<String> {
    (field != "-").then(|| field.to_owned())
}

#[test]
fn rust_plans_match_the_python_reference() {
    let session = CliSessionId::new(SESSION.into()).unwrap();
    let planner = ClaudeLaunch::new(&PythonCodec);
    let mut compared = 0;
    for line in CASES.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let id = f[0];
        let text = prompt(f[6]);
        let raw = RawLaunchOptions {
            freedom: Some(f[1].into()),
            max_turns: optional(f[2]).map(|t| py_int::parse(&t).unwrap()),
            model: optional(f[3]).map(|m| hex_text(&m)),
            reasoning_effort: optional(f[4]),
            network: optional(f[5]).map(|n| n == "true"),
        };
        // P-P05-7 and P-P05-8: caps above i64::MAX and unusable models are refused by Rust at
        // the ctl gate with Rust text; Python fails later or accepts. Compared only for no panic.
        let deviation = id.starts_with("dev-");
        let checked = check_launch_options(&CLAUDE_CAPABILITIES, &raw);
        if f[7] == "ctl_err" {
            let error = checked.expect_err(id);
            assert_eq!(error.message().into_bytes(), unhex(f[8]), "{id}");
            compared += 1;
            continue;
        }
        let Ok(options) = checked else {
            assert!(deviation, "{id}: unexpected refusal");
            continue;
        };
        let request = LaunchRequest {
            session: Some(&session),
            prompt: &text,
            cwd: "/tmp",
            options: &options,
        };
        let plan = planner.plan(&request).unwrap();
        let verified = planner.verify(&request, &plan);
        if f[7] == "build_err" {
            assert!(deviation && verified.is_err(), "{id}");
            continue;
        }
        verified.expect(id);
        assert_eq!(f[7], "ok", "{id}");
        assert_eq!(plan.shape().token(), f[8], "{id}");
        let expected: Vec<String> = f[9]
            .split(',')
            .map(|arg| {
                if arg == "@prompt" {
                    text.clone()
                } else {
                    hex_text(arg)
                }
            })
            .collect();
        assert_eq!(plan.args, expected, "{id}");
        let input = match &plan.stdin {
            StdinPlan::Live(b) | StdinPlan::PipeOnce(b) => Some(b.clone()),
            StdinPlan::Null => None,
        };
        let wanted = match f[10] {
            "-" => None,
            "@prompt" => Some(text.clone().into_bytes()),
            hex => Some(unhex(hex)),
        };
        assert_eq!(input, wanted, "{id}");
        compared += 1;
    }
    assert!(compared > 400, "{compared}");
}
