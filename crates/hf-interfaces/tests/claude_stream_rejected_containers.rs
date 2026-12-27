#![allow(clippy::unwrap_used)]

use hf_application::backend_stream::StreamDecoder;
use hf_domain::{ownership::Id, stream_observation::StreamRecord};
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;

fn assert_unparsable(line: &[u8]) {
    let mut decoder =
        ClaudeStreamDecoder::new(Id::new("a1b2c3d4e5f60718a1b2c3d4e5f60718".to_owned()).unwrap());
    assert_eq!(decoder.line(line), Ok(vec![StreamRecord::Unparsable]));
}

#[test]
fn truncated_object_stays_unparsable() {
    assert_unparsable(b"{");
}

#[test]
fn deep_array_stays_unparsable() {
    let line = format!("{}0{}", "[".repeat(200), "]".repeat(200));
    assert_unparsable(line.as_bytes());
}
