#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn root_activity_and_message_stop_create_debt_that_only_later_result_can_clear() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    root_activity(&mut stream, &mut observation);
    let start = line(format!(
        r#"{{"type":"stream_event","session_id":"{SESSION}","event":{{"type":"message_start"}}}}"#
    ));
    stream.consume(&start, &mut observation).unwrap();
    let stop = line(format!(
        r#"{{"type":"stream_event","session_id":"{SESSION}","event":{{"type":"message_stop"}}}}"#
    ));
    stream.consume(&stop, &mut observation).unwrap();
    assert!(provisional(&stream).is_none());
    assert!(observation.result.is_none());
    result(&mut stream, &mut observation);
    assert_eq!(provisional(&stream), Some(true));
    assert!(observation.result.is_none());
}

#[test]
fn killed_background_pair_is_typed_but_does_not_create_completion_debt() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    stream
        .consume(&started("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&update_killed("task-a"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_stopped("task-a"), &mut observation)
        .unwrap();
    assert!(!stream.malformed());
    assert_eq!(provisional(&stream), Some(true));
    assert!(observation.result.is_none());
}

#[test]
fn split_background_frame_preserves_raw_offsets_and_ordinary_event_sequence() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    let before = stream.next_seq();
    let mut split = started("task-a");
    let midpoint = split.len() / 2;
    let tail = split.split_off(midpoint);
    assert!(stream.consume(&split, &mut observation).unwrap().is_empty());
    assert!(stream.consume(&tail, &mut observation).unwrap().is_empty());
    let event = line(format!(
        r#"{{"type":"assistant","session_id":"{SESSION}","message":{{"content":[{{"type":"text","text":"after"}}]}}}}"#
    ));
    let projected = stream.consume(&event, &mut observation).unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(projected[0].seq, before);
    let expected_offset = (split.len()
        + tail.len()
        + line(format!(r#"{{"type":"system","subtype":"init","session_id":"{SESSION}","tools":[{{"name":"Read"}}]}}"#)).len()) as u64;
    let expected_field = format!(r#""raw_offset":{expected_offset}"#);
    assert!(
        projected[0]
            .body
            .windows(expected_field.len())
            .any(|window| window == expected_field.as_bytes()),
        "event retains its exact raw source offset"
    );
}

#[test]
fn targeted_background_accepts_crlf_and_rejects_an_interior_carriage_return() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    let mut crlf = started("task-crlf");
    assert_eq!(crlf.pop(), Some(b'\n'));
    crlf.extend_from_slice(b"\r\n");
    stream.consume(&crlf, &mut observation).unwrap();
    assert!(!stream.malformed());

    let mut interior = started("task-interior-cr");
    let insert_at = interior.len() / 2;
    interior.insert(insert_at, b'\r');
    stream.consume(&interior, &mut observation).unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
}

#[test]
fn foreground_terminal_notification_then_late_update_is_a_sticky_gap() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream
        .consume(&foreground_started("foreground-a"), &mut observation)
        .unwrap();
    stream
        .consume(&notify_completed("foreground-a"), &mut observation)
        .unwrap();
    stream
        .consume(&update_completed("foreground-a"), &mut observation)
        .unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
}
