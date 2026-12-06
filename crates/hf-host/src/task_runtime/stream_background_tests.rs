#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::stream::Stream;
use super::stream_tests::{SESSION, init, invitation, line};
use hf_domain::{task_lifecycle::ExecutionObservation, task_runtime::ProductionInvitation};

const SUCCESS: &str = r#"{"type":"result","session_id":"123e4567-e89b-12d3-a456-426614174000","subtype":"success","is_error":false,"result":"done"}"#;

fn background_stream() -> Stream {
    Stream::new_background_for_test(&invitation()).unwrap()
}

fn bg(kind: &str, task_id: &str, extra: &str) -> Vec<u8> {
    line(format!(
        r#"{{"type":"system","subtype":"{kind}","session_id":"{SESSION}","task_id":"{task_id}"{extra}}}"#
    ))
}

fn started(task_id: &str) -> Vec<u8> {
    bg("task_started", task_id, r#", "is_backgrounded":true"#)
}

fn foreground_started(task_id: &str) -> Vec<u8> {
    bg("task_started", task_id, r#", "is_backgrounded":false"#)
}

fn progress(task_id: &str) -> Vec<u8> {
    bg("task_updated", task_id, r#", "patch":{}"#)
}

fn update_completed(task_id: &str) -> Vec<u8> {
    bg(
        "task_updated",
        task_id,
        r#", "patch":{"status":"completed"}"#,
    )
}

fn notify_completed(task_id: &str) -> Vec<u8> {
    bg("task_notification", task_id, r#", "status":"completed""#)
}

fn update_killed(task_id: &str) -> Vec<u8> {
    bg("task_updated", task_id, r#", "patch":{"status":"killed"}"#)
}

fn notify_stopped(task_id: &str) -> Vec<u8> {
    bg("task_notification", task_id, r#", "status":"stopped""#)
}

fn result(stream: &mut Stream, observation: &mut ExecutionObservation) {
    stream.consume(&line(SUCCESS.into()), observation).unwrap();
}

fn root_activity(stream: &mut Stream, observation: &mut ExecutionObservation) {
    let bytes = line(format!(
        r#"{{"type":"assistant","session_id":"{SESSION}","message":{{"id":"root-turn","content":[{{"type":"text","text":"working"}}]}}}}"#
    ));
    stream.consume(&bytes, observation).unwrap();
}

fn provisional(stream: &Stream) -> Option<bool> {
    stream
        .provisional_result_for_test()
        .map(|(witness, summary)| witness.success && summary.is_some())
}

#[test]
fn background_frame_before_init_latches_gap_without_accepting_init_later() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
    stream
        .consume(
            &line(format!(
                r#"{{"type":"system","subtype":"init","session_id":"{SESSION}","tools":[]}}"#
            )),
            &mut observation,
        )
        .unwrap();
    assert!(stream.malformed());
}

#[test]
fn duplicate_init_after_root_init_is_a_sticky_gap() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    init(&mut stream, &mut observation);
    assert!(stream.malformed());
    assert!(observation.observation_gap);
    assert!(provisional(&stream).is_none());
}

#[test]
fn first_completed_background_task_creates_debt_and_matching_repeat_does_not_reopen_it() {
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
    assert!(provisional(&stream).is_none());
    stream
        .consume(&update_completed("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_completed("task-a"), &mut observation)
        .unwrap();
    assert!(!stream.malformed());
    root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    assert_eq!(provisional(&stream), Some(true));
    assert!(observation.result.is_none());
}

#[test]
fn completion_during_root_turn_still_requires_a_following_result() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    root_activity(&mut stream, &mut observation);
    stream
        .consume(&update_completed("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_completed("task-a"), &mut observation)
        .unwrap();
    result(&mut stream, &mut observation);
    assert!(provisional(&stream).is_none());
    root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    assert_eq!(provisional(&stream), Some(true));
}

#[test]
fn mismatched_terminal_pair_and_conflicting_terminal_reports_latch_gap() {
    for (first, second) in [
        (update_completed("task-a"), notify_stopped("task-a")),
        (update_killed("task-a"), notify_completed("task-a")),
    ] {
        let mut stream = background_stream();
        let mut observation = ExecutionObservation::default();
        init(&mut stream, &mut observation);
        stream
            .consume(&started("task-a"), &mut observation)
            .unwrap();
        stream.consume(&first, &mut observation).unwrap();
        stream.consume(&second, &mut observation).unwrap();
        assert!(stream.malformed());
        assert!(observation.observation_gap);
    }
}

#[test]
fn a_single_terminal_half_never_qualifies_a_provisional_result() {
    for terminal in [update_killed("task-a"), notify_stopped("task-a")] {
        let mut stream = background_stream();
        let mut observation = ExecutionObservation::default();
        init(&mut stream, &mut observation);
        result(&mut stream, &mut observation);
        stream
            .consume(&started("task-a"), &mut observation)
            .unwrap();
        stream.consume(&terminal, &mut observation).unwrap();
        assert!(provisional(&stream).is_none());
        assert!(observation.result.is_none());
    }
}

#[test]
fn unmatched_progress_and_reused_background_id_latch_gap() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream
        .consume(&progress("missing"), &mut observation)
        .unwrap();
    assert!(stream.malformed());

    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    assert!(stream.malformed());
}

#[test]
fn production_invitation_still_uses_one_shot_stream_semantics() {
    let invitation: ProductionInvitation = invitation();
    let mut stream = Stream::new(&invitation).unwrap();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    assert!(observation.result.is_some());
    assert!(stream.close_input());
}

#[path = "stream_background_framing_tests.rs"]
mod framing;
#[path = "stream_background_inventory_tests.rs"]
mod inventory;
#[path = "stream_background_result_tests.rs"]
mod results;
#[path = "stream_background_snapshot_tests.rs"]
mod snapshot;
