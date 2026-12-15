#![allow(clippy::unwrap_used)]

use hf_domain::{ctl::identity::PRODUCT_VERSION, task_read::TaskId};
use hf_interfaces::task_runtime::initial_user_message;
use serde_json::{Value, json};

const TASK: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const AT: &str = "2026-01-10T10:00:00+00:00";

fn task() -> TaskId {
    TaskId::new(TASK.into()).unwrap()
}

#[test]
fn initial_message_has_the_canonical_envelope_and_escaped_prompt() {
    let prompt = "Read \"README\".\nThen inspect café \\ files.";
    let event = initial_user_message(&task(), prompt, AT).unwrap();
    let expected = json!({
        "product": "harflow", "format": "harflow.event", "v": 1,
        "product_version": PRODUCT_VERSION, "seq": 1, "observed_at": AT,
        "source_ts": null, "raw_offset": null, "task_id": TASK,
        "kind": "user_message", "text": prompt, "source": "initial"
    });
    assert!(!event.truncated);
    assert_eq!(event.body, serde_json::to_vec(&expected).unwrap());
}

#[test]
fn initial_message_bounds_unicode_and_preserves_identity_for_heavily_escaped_text() {
    for (prompt, preview) in [
        ("🦀".repeat(2001), format!("{}...", "🦀".repeat(2000))),
        (
            "\u{0001}".repeat(2001),
            format!("{}...", "\u{0001}".repeat(2000)),
        ),
    ] {
        let event = initial_user_message(&task(), &prompt, AT).unwrap();
        assert!(event.truncated);
        assert!(event.body.len() <= 16_384);
        let body: Value = serde_json::from_slice(&event.body).unwrap();
        assert_eq!(body["task_id"], TASK);
        assert_eq!(body["kind"], "user_message");
        assert_eq!(body["source"], "initial");
        assert_eq!(body["text"], preview);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["raw_offset"], Value::Null);
        assert_eq!(body["source_ts"], Value::Null);
        assert!(body.get("oversized").is_none());
    }
    let exact = initial_user_message(&task(), &"🦀".repeat(2000), AT).unwrap();
    assert!(!exact.truncated);
    let body: Value = serde_json::from_slice(&exact.body).unwrap();
    assert!(body.get("truncated").is_none());
}
