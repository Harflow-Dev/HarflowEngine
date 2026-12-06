#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_domain::{backend::BackendError, ownership::Id};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome, decode_background_frame};
use serde_json::{Value, json};

const SESSION: &str = "session-1";
const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";

fn inventory(tasks: Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&json!({
        "type": "system",
        "subtype": "background_tasks_changed",
        "session_id": SESSION,
        "tasks": tasks,
    }))
    .unwrap();
    bytes.push(b'\n');
    bytes
}

fn task(id: &str) -> Value {
    json!({
        "task_id": id,
        "run_id": format!("run-{id}"),
        "task_type": "bash",
        "description": "synthetic background task",
    })
}

fn guarded(input: &[u8]) -> Outcome {
    let attempt = Id::new(ATTEMPT.to_owned()).unwrap();
    let mut decoder =
        Decoder::new_production_background(attempt, Limits::default(), SESSION).unwrap();
    let mut offset = 0;
    loop {
        let feed = decoder.feed(&input[offset..]);
        offset += feed.consumed;
        if !matches!(feed.outcome, Outcome::NeedMore) {
            assert_eq!(offset, input.len());
            return feed.outcome;
        }
        assert!(feed.consumed > 0 || offset == input.len());
        if offset == input.len() {
            return feed.outcome;
        }
    }
}

#[test]
fn guarded_decoder_accepts_empty_and_bounded_inventory_metadata_only() {
    assert_eq!(guarded(&inventory(json!([]))), Outcome::BackgroundInventory);
    assert_eq!(
        guarded(&inventory(json!([task("untracked")]))),
        Outcome::BackgroundInventory
    );
    assert_eq!(
        guarded(&inventory(json!(
            (0..64)
                .map(|n| task(&format!("task-{n}")))
                .collect::<Vec<_>>()
        ))),
        Outcome::BackgroundInventory
    );
}

#[test]
fn inventory_shape_session_parent_duplicates_and_limits_fail_closed() {
    for tasks in [Value::Null, json!({}), json!([{"task_id":"x"}])] {
        assert_eq!(
            guarded(&inventory(tasks)),
            Outcome::Fault(BackendError::Shape)
        );
    }
    assert_eq!(
        guarded(&inventory(json!(
            (0..65)
                .map(|n| task(&format!("task-{n}")))
                .collect::<Vec<_>>()
        ))),
        Outcome::Fault(BackendError::Budget)
    );
    assert_eq!(
        guarded(&inventory(json!([task("same"), task("same")]))),
        Outcome::Fault(BackendError::Shape)
    );

    let mut wrong_session: Value = serde_json::from_slice(&inventory(json!([]))[..]).unwrap();
    wrong_session["session_id"] = json!("other-session");
    let mut bytes = serde_json::to_vec(&wrong_session).unwrap();
    bytes.push(b'\n');
    assert_eq!(guarded(&bytes), Outcome::Fault(BackendError::Session));

    let mut child: Value = serde_json::from_slice(&inventory(json!([]))[..]).unwrap();
    child["parent_tool_use_id"] = json!("tool-1");
    let mut bytes = serde_json::to_vec(&child).unwrap();
    bytes.push(b'\n');
    assert_eq!(guarded(&bytes), Outcome::Fault(BackendError::Unsupported));

    assert_eq!(
        guarded(&inventory(json!([{
            "task_id":"t", "run_id":"r", "task_type":"bash",
            "description":"x".repeat(4097)
        }]))),
        Outcome::Fault(BackendError::Budget)
    );
}

#[test]
fn ordinary_background_decoder_does_not_admit_inventory_records() {
    let raw = inventory(json!([task("untracked")]));
    let body = raw.strip_suffix(b"\n").unwrap();
    assert_eq!(
        decode_background_frame(body, SESSION, Limits::default()),
        Ok(None)
    );
}
