#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! EOF selection keeps the original stream unchanged until confirmed publication.
use super::{
    stream::Stream,
    stream_tests::{SESSION, init, invitation, line},
};
use hf_domain::task_lifecycle::ExecutionObservation;

fn result(session: &str, success: bool) -> Vec<u8> {
    format!(
        r#"{{"type":"result","session_id":"{session}","subtype":"{}","is_error":{},"result":"done"}}"#,
        if success { "success" } else { "error_during_execution" }, !success,
    ).into_bytes()
}

#[test]
fn eof_peek_is_immutable_and_requires_exact_session_endpoint_and_quiescence() {
    let mut stream = Stream::new(&invitation()).unwrap();
    let mut observation = ExecutionObservation::default();
    let bytes = result(SESSION, true);
    stream.consume(&bytes, &mut observation).unwrap();
    assert!(
        stream
            .peek_eof_result(stream.offset, "2026-01-01T00:00:00Z")
            .is_none()
    );

    let mut stream = Stream::new(&invitation()).unwrap();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream.consume(&bytes, &mut observation).unwrap();
    let end = stream.offset;
    assert!(
        stream
            .peek_eof_result(end + 1, "2026-01-01T00:00:00Z")
            .is_none()
    );
    let first = stream.peek_eof_result(end, "2026-01-01T00:00:00Z").unwrap();
    let second = stream.peek_eof_result(end, "2026-01-01T00:00:00Z").unwrap();
    assert_eq!(first.result, second.result);
    assert_eq!(first.usage, second.usage);
    assert!(observation.result.is_none());
    stream.commit_eof_result(second).unwrap();
    assert!(
        stream
            .peek_eof_result(end, "2026-01-01T00:00:00Z")
            .is_none()
    );
    assert_eq!(stream.summary().unwrap().0, "done");
}

#[test]
fn foreign_failed_duplicate_and_open_tool_results_are_ineligible() {
    for bytes in [
        result("foreign", true),
        result(SESSION, false),
        b"{not json".to_vec(),
    ] {
        let mut stream = Stream::new(&invitation()).unwrap();
        let mut observation = ExecutionObservation::default();
        init(&mut stream, &mut observation);
        stream.consume(&bytes, &mut observation).unwrap();
        assert!(stream.peek_eof_result(stream.offset, "now").is_none());
        assert!(observation.result.is_none());
    }
    let mut stream = Stream::new(&invitation()).unwrap();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream
        .consume(
            &line(String::from_utf8(result(SESSION, true)).unwrap()),
            &mut observation,
        )
        .unwrap();
    stream
        .consume(&result(SESSION, true), &mut observation)
        .unwrap();
    assert!(stream.peek_eof_result(stream.offset, "now").is_none());

    let mut stream = Stream::new(&invitation()).unwrap();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    let call = line(format!(
        r#"{{"type":"assistant","session_id":"{SESSION}","message":{{"content":[{{"type":"tool_use","id":"call-1","name":"Read","input":{{}}}}]}}}}"#
    ));
    stream.consume(&call, &mut observation).unwrap();
    stream
        .consume(&result(SESSION, true), &mut observation)
        .unwrap();
    assert!(stream.peek_eof_result(stream.offset, "now").is_none());
}
