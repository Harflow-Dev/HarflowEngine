#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Shared helpers for the `ClaudeStreamDecoder` tests.
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::stream_observation::Denial;
use hf_domain::{ownership::Id, stream_observation::StreamRecord};
use hf_interfaces::claude_ndjson::{ClaudeStreamDecoder, Decoded};
use serde_json::{Value, json};

pub const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";

pub fn decoder() -> ClaudeStreamDecoder {
    ClaudeStreamDecoder::new(Id::new(ATTEMPT.to_owned()).unwrap())
}
/// Decodes one JSON value as a line; the caller commits or rolls back.
pub fn decode(d: &mut ClaudeStreamDecoder, v: &Value) -> Result<Decoded, LineFault> {
    d.decode(v.to_string().as_bytes())
}
/// Decodes one JSON value and commits it.
pub fn commit(d: &mut ClaudeStreamDecoder, v: &Value) -> Decoded {
    let decoded = decode(d, v).unwrap();
    d.commit();
    decoded
}
/// The stream facts of a line decoded by a fresh decoder.
pub fn facts(v: &Value) -> Vec<StreamRecord> {
    decode(&mut decoder(), v).unwrap().stream
}
pub fn fault(v: &Value) -> LineFault {
    decode(&mut decoder(), v).unwrap_err()
}
pub fn init(version: &str) -> Value {
    json!({"type": "system", "subtype": "init", "session_id": "s1", "claude_code_version": version})
}
pub fn assistant(blocks: Value) -> Value {
    json!({"type": "assistant", "session_id": "s1", "message": {"content": blocks}})
}
pub fn user(blocks: Value) -> Value {
    json!({"type": "user", "session_id": "s1", "message": {"content": blocks}})
}
pub fn result(extra: Value) -> Value {
    let mut v =
        json!({"type": "result", "session_id": "s1", "subtype": "success", "is_error": false});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}
pub fn stream_event(inner: Value) -> Value {
    json!({"type": "stream_event", "session_id": "s1", "parent_tool_use_id": null, "event": inner})
}

pub const APPROVAL: &str = "This command requires approval";
pub const DENY: &str = "Permission to use Bash with command git push has been denied.";

pub fn tool_use(id: &str, name: &str, input: Value) -> Value {
    assistant(json!([{"type": "tool_use", "id": id, "name": name, "input": input}]))
}
pub fn tool_error(id: &str, content: Value) -> Value {
    user(json!([{"type": "tool_result", "tool_use_id": id, "is_error": true, "content": content}]))
}
pub fn denial_bodies(records: &[StreamRecord]) -> Option<Vec<Value>> {
    records.iter().find_map(|r| match r {
        StreamRecord::Denials(all) => Some(all.iter().map(body).collect()),
        _ => None,
    })
}
pub fn body(d: &Denial) -> Value {
    serde_json::from_str(&d.body.0).unwrap()
}
pub fn versioned(version: &str) -> ClaudeStreamDecoder {
    let mut d = decoder();
    commit(&mut d, &init(version));
    d
}
pub fn first(d: &ClaudeStreamDecoder) -> Value {
    d.classified_denials(&[]).remove(0)
}
/// A full single-tool flow: tool use, tool error text, then a result naming the denial.
pub fn flow(version: &str, text: &str) -> Value {
    let mut d = versioned(version);
    commit(
        &mut d,
        &tool_use("t1", "Bash", json!({"command": "git push"})),
    );
    commit(&mut d, &tool_error("t1", json!(text)));
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let mut all = d.classified_denials(&[]);
    assert_eq!(all.len(), 1, "{text}");
    all.remove(0)
}
