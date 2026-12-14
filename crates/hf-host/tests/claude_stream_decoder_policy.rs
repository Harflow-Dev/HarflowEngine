#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_application::backend_stream::{BackendStreamPolicy, StreamDecoder, settle_status};
use hf_backends::claude::ClaudeStreamPolicy;
use hf_domain::ownership::Id;
use hf_domain::stream_observation::{ExitObservation, StreamAccumulator, TerminalStatus};
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;

#[test]
fn missing_oversized_denial_evidence_blocks_turn_cap_continuation() {
    let mut decoder =
        ClaudeStreamDecoder::new(Id::new("a1b2c3d4e5f60718a1b2c3d4e5f60718".to_owned()).unwrap());
    let result = format!(
        r#"{{"type":"result","session_id":"s1","subtype":"error_max_turns","is_error":false,"permission_denials":[{{"tool_use_id":"t1","payload":"{}"}}]}}"#,
        "x".repeat(300_000)
    );
    let records = decoder.line(result.as_bytes()).unwrap();
    decoder.commit();

    let mut accumulated = StreamAccumulator::default();
    for record in records {
        accumulated.apply(record);
    }
    assert_eq!(accumulated.denials.len(), 1);
    assert!(
        accumulated.denials[0]
            .body
            .0
            .contains("denial_evidence_limit")
    );
    assert_eq!(
        ClaudeStreamPolicy.continuation_reason(&accumulated, ExitObservation::Code(0)),
        None
    );
    assert_eq!(
        settle_status(
            &ClaudeStreamPolicy,
            &accumulated,
            ExitObservation::Code(0),
            false,
            false,
        ),
        TerminalStatus::TimedOut
    );
    assert!(accumulated.failure_diagnostic.is_none());
}
