#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use hf_application::owner_runtime::DigestPort;

#[test]
fn background_success_is_provisional_and_not_written_to_durable_observation() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    assert_eq!(provisional(&stream), Some(true));
    assert!(observation.result.is_none());
    assert!(stream.summary().is_none());
    assert!(!stream.close_input());
}

#[test]
fn background_failure_is_provisional_but_malformed_input_suppresses_it() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    let failure = line(format!(
        r#"{{"type":"result","session_id":"{SESSION}","subtype":"error_during_execution","is_error":true,"result":"partial"}}"#
    ));
    stream.consume(&failure, &mut observation).unwrap();
    assert_eq!(provisional(&stream), Some(false));
    stream.consume(b"not json\n", &mut observation).unwrap();
    assert!(stream.malformed() && observation.observation_gap);
    assert!(provisional(&stream).is_none());
    assert!(observation.result.is_none());
}

#[test]
fn later_success_does_not_erase_failed_result_witness_or_create_summary() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    root_activity(&mut stream, &mut observation);
    let failed = line(format!(
        r#"{{"type":"result","session_id":"{SESSION}","subtype":"error_during_execution","is_error":true,"result":"failed"}}"#
    ));
    let failed_end = stream.offset + failed.len() as u64;
    stream.consume(&failed, &mut observation).unwrap();
    root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    let (witness, summary) = stream.provisional_result_for_test().unwrap();
    assert!(!witness.success);
    assert_eq!(witness.source_end, failed_end);
    assert_eq!(
        witness.digest,
        hf_storage::Sha256Digest.digest_parts(&[&failed])
    );
    assert!(summary.is_none());
    assert!(stream.summary().is_none());
    assert!(observation.result.is_none());
}

#[test]
fn observation_loss_cannot_expose_an_earlier_success_as_provisional() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    observation.normalized_event_bytes = 64 * 1024 * 1024 - 131_172;
    root_activity(&mut stream, &mut observation);
    assert!(observation.observation_gap);
    assert!(provisional(&stream).is_none());
    assert!(observation.result.is_none());
}

#[test]
fn ordinary_preview_trim_without_a_gap_keeps_success_eligible() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    let text = "x".repeat(2_500);
    let assistant = line(format!(
        r#"{{"type":"assistant","session_id":"{SESSION}","message":{{"content":[{{"type":"text","text":"{text}"}}]}}}}"#
    ));
    let events = stream.consume(&assistant, &mut observation).unwrap();
    assert_eq!(events.len(), 1);
    assert!(observation.event_projection_truncated);
    assert!(!observation.observation_gap);
    assert!(!stream.malformed());
    result(&mut stream, &mut observation);
    assert!(observation.event_projection_truncated);
    assert_eq!(provisional(&stream), Some(true));
}

#[test]
fn overlapping_completions_remain_owed_until_the_last_task_has_a_root_result() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&started("task-b"), &mut observation)
        .unwrap();
    stream
        .consume(&update_completed("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&update_completed("task-b"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_completed("task-b"), &mut observation)
        .unwrap();
    root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    stream
        .consume(&notify_completed("task-a"), &mut observation)
        .unwrap();
    assert!(!stream.malformed());
    assert!(provisional(&stream).is_none());
    root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    assert_eq!(provisional(&stream), Some(true));
}

#[test]
fn successful_result_followed_by_unsettled_completion_stays_ineligible_at_eof() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&update_completed("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_completed("task-a"), &mut observation)
        .unwrap();
    assert!(!stream.finish());
    assert!(provisional(&stream).is_none());
    assert!(observation.result.is_none());
}
