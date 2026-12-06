#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{
    Stream, background_stream, init, line, notify_completed, result, started, update_completed,
};
use hf_domain::{ownership::Id, task_lifecycle::ExecutionObservation};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome};

const TASK: &str = "task-a";

fn inventory(tasks: &str) -> Vec<u8> {
    line(format!(
        r#"{{"type":"system","subtype":"background_tasks_changed","session_id":"{}","tasks":{tasks}}}"#,
        super::super::stream_tests::SESSION
    ))
}

fn repeat_init() -> Vec<u8> {
    line(format!(
        r#"{{"type":"system","subtype":"init","session_id":"{}","tools":[{{"name":"Read"}}]}}"#,
        super::super::stream_tests::SESSION
    ))
}

fn repeat_init_with(session: &str, parent: &str) -> Vec<u8> {
    line(format!(
        r#"{{"type":"system","subtype":"init","session_id":"{session}"{parent},"tools":[{{"name":"Read"}}]}}"#
    ))
}

fn decode_repeat_init(frame: &[u8]) -> Outcome {
    let attempt = Id::new("a1b2c3d4e5f60718a1b2c3d4e5f60718".into()).unwrap();
    let mut decoder = Decoder::new_production_background(
        attempt,
        Limits::default(),
        super::super::stream_tests::SESSION,
    )
    .unwrap();
    let feed = decoder.feed(frame);
    assert_eq!(feed.consumed, frame.len());
    feed.outcome
}

fn completed_task(stream: &mut Stream, observation: &mut ExecutionObservation, task_id: &str) {
    stream.consume(&started(task_id), observation).unwrap();
    stream
        .consume(&update_completed(task_id), observation)
        .unwrap();
    stream
        .consume(&notify_completed(task_id), observation)
        .unwrap();
}

fn place_snapshot(placement: usize, stream: &mut Stream, observation: &mut ExecutionObservation) {
    init(stream, observation);
    result(stream, observation);
    if placement != 1 {
        stream.consume(&started(TASK), observation).unwrap();
    }
    if placement >= 2 {
        stream
            .consume(&update_completed(TASK), observation)
            .unwrap();
    }
    if placement == 3 {
        stream
            .consume(&notify_completed(TASK), observation)
            .unwrap();
        stream.consume(&repeat_init(), observation).unwrap();
    }
}

#[test]
fn inventory_snapshots_are_state_neutral_at_qualified_positions() {
    for placement in 0..4 {
        let mut stream = background_stream();
        let mut observation = ExecutionObservation::default();
        place_snapshot(placement, &mut stream, &mut observation);

        let events_before = stream.next_seq();
        let raw_before = stream.offset;
        let candidate_before = stream
            .provisional_result_for_test()
            .map(|(witness, summary)| (witness.clone(), summary.map(str::to_owned)));
        let bytes = inventory(
            r#"[{"task_id":"untracked","run_id":"run-x","task_type":"bash","description":"metadata only"}]"#,
        );
        let events = stream.consume(&bytes, &mut observation).unwrap();

        assert!(events.is_empty(), "placement {placement}");
        assert_eq!(stream.next_seq(), events_before, "placement {placement}");
        assert_eq!(
            stream.offset,
            raw_before + bytes.len() as u64,
            "placement {placement}"
        );
        assert!(!stream.malformed(), "placement {placement}");
        assert!(!observation.observation_gap, "placement {placement}");
        assert_eq!(observation.result, None, "placement {placement}");
        assert_eq!(
            stream
                .provisional_result_for_test()
                .map(|(witness, summary)| (witness.clone(), summary.map(str::to_owned))),
            candidate_before,
            "placement {placement}"
        );
    }
}

#[test]
fn ordinary_stream_path_does_not_gain_inventory_admission() {
    let mut stream = Stream::new(&super::super::stream_tests::invitation()).unwrap();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    stream.consume(&inventory("[]"), &mut observation).unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
    assert_eq!(stream.provisional_result_for_test(), None);
}

#[test]
fn snapshot_effects_and_wrong_session_refuse_without_mutating_sequence() {
    for frame in [
        format!(
            r#"{{"type":"system","subtype":"background_tasks_changed","session_id":"{}","tasks":[],"message":{{"content":[{{"type":"tool_use"}}]}}}}"#,
            super::super::stream_tests::SESSION
        ),
        r#"{"type":"system","subtype":"background_tasks_changed","session_id":"other","tasks":[]}"#
            .to_owned(),
    ] {
        let mut stream = background_stream();
        let mut observation = ExecutionObservation::default();
        init(&mut stream, &mut observation);
        let sequence = stream.next_seq();
        stream.consume(&line(frame), &mut observation).unwrap();
        assert!(stream.malformed());
        assert!(observation.observation_gap);
        assert_eq!(stream.next_seq(), sequence);
    }
}

#[test]
fn one_repeat_init_is_suppressed_per_closed_completion_debt_interval() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    completed_task(&mut stream, &mut observation, "task-a");

    let first_frontier = stream.next_seq();
    stream.consume(&repeat_init(), &mut observation).unwrap();
    assert!(!stream.malformed());
    assert_eq!(stream.next_seq(), first_frontier);
    super::root_activity(&mut stream, &mut observation);
    result(&mut stream, &mut observation);

    completed_task(&mut stream, &mut observation, "task-b");
    let second_frontier = stream.next_seq();
    stream.consume(&repeat_init(), &mut observation).unwrap();
    assert!(!stream.malformed());
    assert!(!observation.observation_gap);
    assert_eq!(stream.next_seq(), second_frontier);
}

#[test]
fn a_second_repeat_init_in_the_same_completion_debt_interval_is_malformed() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    result(&mut stream, &mut observation);
    completed_task(&mut stream, &mut observation, "task-a");
    stream.consume(&repeat_init(), &mut observation).unwrap();
    let frontier = stream.next_seq();
    stream.consume(&repeat_init(), &mut observation).unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
    assert_eq!(stream.next_seq(), frontier);
}

#[test]
fn repeat_init_requires_closed_debt_and_root_provenance() {
    let session = super::super::stream_tests::SESSION;
    for (case, frame) in [
        ("no-debt", repeat_init()),
        ("restarted-root-activity", repeat_init()),
        ("wrong-session", repeat_init_with("other-session", "")),
        (
            "child-parent",
            repeat_init_with(session, r#", "parent_tool_use_id":"tool-1""#),
        ),
    ] {
        let mut stream = background_stream();
        let mut observation = ExecutionObservation::default();
        init(&mut stream, &mut observation);
        result(&mut stream, &mut observation);
        if case != "no-debt" {
            completed_task(&mut stream, &mut observation, "task-a");
        }
        if case == "restarted-root-activity" {
            super::root_activity(&mut stream, &mut observation);
        }

        assert!(
            matches!(decode_repeat_init(&frame), Outcome::Event(_)),
            "{case}"
        );

        let frontier = stream.next_seq();
        stream.consume(&frame, &mut observation).unwrap();
        assert!(stream.malformed(), "{case}");
        assert!(observation.observation_gap, "{case}");
        assert_eq!(stream.next_seq(), frontier, "{case}");
    }
}
