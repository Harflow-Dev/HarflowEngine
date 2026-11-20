//! Bounded supervision projection and the vocabulary retained by listing headers.
use hf_domain::ctl::{
    caller::IdentityVerdict,
    task_projection::{Supervision, owner_capture, verdict_label},
};
use serde_json::{Map, Value, json};

fn input(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|value| {
        [
            "open",
            "closed",
            "closed_with_owner",
            "unknown",
            "not_applicable",
        ]
        .contains(value)
    })
}
fn capture(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|value| ["live", "lost_with_owner", "unknown", "observed_terminal"].contains(value))
}
pub(super) fn apply(document: &mut Map<String, Value>, observed: &Supervision) {
    let mut supervision = document
        .get("supervision")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let capture = owner_capture(observed.owner).as_str();
    supervision.insert("owner_state".into(), json!(verdict_label(observed.owner)));
    supervision.insert(
        "process_state".into(),
        json!(verdict_label(observed.process)),
    );
    supervision.insert("capture_state".into(), json!(capture));
    if observed.owner == IdentityVerdict::Dead {
        supervision.insert("live_input_state".into(), json!("closed_with_owner"));
        document.insert("input_channel".into(), json!("closed_with_owner"));
    }
    document.insert("supervision".into(), Value::Object(supervision));
    document.insert("output_capture".into(), json!(capture));
}
pub(super) fn nonterminal(document: &Map<String, Value>) -> bool {
    document.get("observed_exit") == Some(&Value::Bool(false))
        || document.get("status").and_then(Value::as_str) == Some("running")
}
/// Drop historical extras only when the containing header needs trimming. These four
/// fields and their aliases have fixed vocabularies, so protecting them is bounded.
pub(super) fn retain_minimal(document: &mut Map<String, Value>) {
    let mut minimal = Map::new();
    if let Some(map) = document.get("supervision").and_then(Value::as_object) {
        for key in ["owner_state", "process_state"] {
            if let Some(value) = map
                .get(key)
                .and_then(Value::as_str)
                .filter(|value| ["alive", "dead", "undecidable"].contains(value))
            {
                minimal.insert(key.into(), json!(value));
            }
        }
        if let Some(value) = capture(map.get("capture_state")) {
            minimal.insert("capture_state".into(), json!(value));
        }
        if let Some(value) = input(map.get("live_input_state")) {
            minimal.insert("live_input_state".into(), json!(value));
        }
    }
    if minimal.is_empty() {
        document.remove("supervision");
    } else {
        document.insert("supervision".into(), Value::Object(minimal));
    }
    if capture(document.get("output_capture")).is_none() {
        document.remove("output_capture");
    }
    if input(document.get("input_channel")).is_none() {
        document.remove("input_channel");
    }
}
