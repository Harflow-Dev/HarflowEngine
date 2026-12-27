//! Field decoders shared by the Codex oracle replays (fixtures/codex_launch_p23b).
#![allow(dead_code)]
use hf_application::backend_launch::PlanRefusal;
use hf_domain::launch_options::{Freedom, LaunchOptions, ReasoningEffort, StdinPlan, TurnCap};

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}
pub fn hex_text(text: &str) -> String {
    String::from_utf8(unhex(text)).unwrap()
}
/// `-` is absent; anything else (possibly empty) is a hex-encoded value.
pub fn optional_hex(field: &str) -> Option<String> {
    (field != "-").then(|| hex_text(field))
}
pub fn network(field: &str) -> Option<bool> {
    (field != "-").then(|| field == "true")
}
pub fn prompt(field: &str) -> String {
    let mut parts = field.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("h"), Some(hex), None) => hex_text(hex),
        (Some("r"), Some(unit), Some(count)) => hex_text(unit).repeat(count.parse().unwrap()),
        _ => panic!("prompt field {field}"),
    }
}
/// A comma-separated list of hex values, `@prompt` standing for the prompt itself.
pub fn args(field: &str, prompt: &str) -> Vec<String> {
    if field.is_empty() {
        return Vec::new();
    }
    field
        .split(',')
        .map(|arg| {
            if arg == "@prompt" {
                prompt.to_owned()
            } else {
                hex_text(arg)
            }
        })
        .collect()
}
pub fn hex_list(field: &str) -> Vec<String> {
    if field == "-" {
        return Vec::new();
    }
    field.split(',').map(hex_text).collect()
}
pub fn launch_options(f: &[&str]) -> LaunchOptions {
    LaunchOptions {
        freedom: Freedom::parse(f[1]).unwrap(),
        max_turns: None,
        model: optional_hex(f[3]),
        reasoning_effort: optional_hex(f[4]).and_then(|e| ReasoningEffort::parse(&e)),
        network: network(f[2]),
    }
}
pub fn turn_cap(field: &str) -> Option<TurnCap> {
    (field != "-")
        .then(|| TurnCap::new(field.parse().unwrap()))
        .flatten()
}
pub fn stdin_bytes(plan: &StdinPlan) -> Option<&[u8]> {
    match plan {
        StdinPlan::Live(b) | StdinPlan::PipeOnce(b) => Some(b),
        StdinPlan::Null => None,
    }
}
/// How a Python build error maps onto the planner's refusal classes.
pub fn expected_refusal(kind: &str, message: &str) -> PlanRefusal {
    match (kind, message.starts_with("prompt must be")) {
        ("UnsupportedCapability", _) => PlanRefusal::Capability,
        ("ValueError", true) => PlanRefusal::InvalidPrompt,
        ("ValueError", false) => PlanRefusal::Unsafe("codex mints its own session id"),
        ("UnsafeInvocationError", _) => PlanRefusal::Unsafe("any"),
        other => panic!("unmapped Python error {other:?}"),
    }
}
/// `Unsafe` reasons differ per check, so an `Unsafe` expectation only fixes the class.
pub fn same_class(got: &PlanRefusal, want: &PlanRefusal) -> bool {
    match (got, want) {
        (PlanRefusal::Unsafe(g), PlanRefusal::Unsafe(w)) => {
            *w == "any" && *g != "codex mints its own session id" || g == w
        }
        (g, w) => g == w,
    }
}
