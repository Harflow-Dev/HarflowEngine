//! Correlation and authority boundaries for ordinary permission frames.
use super::{
    cancel_subprocess::require_case,
    driver::{SESSION, init_line, result_line},
    serial_case,
    writer_cases::seeded,
    writer_permission_cases::line,
};
use crate::task_runtime::stream::Stream;
use hf_domain::task_lifecycle::ExecutionObservation;

fn turn_event(kind: &str, index: Option<u64>) -> Vec<u8> {
    let index = index.map_or(String::new(), |i| format!(r#","index":{i}"#));
    format!(
        r#"{{"type":"stream_event","session_id":"{SESSION}","event":{{"type":"{kind}"{index}}}}}"#
    )
    .bytes()
    .chain(*b"\n")
    .collect()
}

fn prefix(stream: &mut Stream, obs: &mut ExecutionObservation, through: usize) {
    for n in 1..=through {
        stream.consume(&line(n), obs).unwrap();
    }
    assert!(!stream.malformed());
}

fn reject_invalid_initialization(invitation: &hf_domain::task_runtime::ProductionInvitation) {
    let init = String::from_utf8(init_line()).unwrap();
    for invalid in [
        init.replace(SESSION, "foreign-session"),
        init.replace(r#""tools":"#, r#""parent_tool_use_id":"child","tools":"#),
    ] {
        let mut stream = Stream::new(invitation).unwrap();
        let mut obs = ExecutionObservation::default();
        stream.consume(invalid.as_bytes(), &mut obs).unwrap();
        assert!(stream.malformed() && obs.observation_gap);
        assert!(!stream.initialized);
        assert!(stream.consume(&line(19), &mut obs).unwrap().is_empty());
        assert!(obs.result.is_none());
    }
}

fn prepare_mode(mode: &str, stream: &mut Stream, obs: &mut ExecutionObservation) {
    match mode {
        "before-init" => (),
        "no-tool" => {
            stream.consume(&line(1), obs).unwrap();
        }
        "child" => {
            stream.consume(&line(1), obs).unwrap();
            let child = String::from_utf8(line(13)).unwrap().replace(
                r#""parent_tool_use_id":null"#,
                r#""parent_tool_use_id":"parent""#,
            );
            stream.consume(child.as_bytes(), obs).unwrap();
            assert_eq!(
                stream.tools,
                vec![(Some("parent".into()), "toolu_SCRUBBED0002".into())]
            );
        }
        "after-tool" => {
            prefix(stream, obs, 18);
            stream.consume(&line(20), obs).unwrap();
        }
        "after-result" => {
            stream.consume(&line(1), obs).unwrap();
            stream.consume(&result_line(r#""done""#), obs).unwrap();
        }
        _ => {
            prefix(stream, obs, 18);
            if matches!(mode, "open-turn" | "open-block") {
                stream
                    .consume(&turn_event("message_start", None), obs)
                    .unwrap();
            }
            if mode == "open-block" {
                stream
                    .consume(&turn_event("content_block_start", Some(0)), obs)
                    .unwrap();
            }
        }
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn permission_requires_a_closed_turn_and_outstanding_root_tool() {
    require_case(
        "task_runtime::tests::writer_permission_boundary_cases::permission_requires_a_closed_turn_and_outstanding_root_tool",
    );
    let _serial = serial_case();
    let (_ctx, seed) = seeded("permission-boundaries");
    reject_invalid_initialization(&seed.invitation);
    for mode in [
        "before-init",
        "no-tool",
        "foreign",
        "open-turn",
        "open-block",
        "child",
        "after-tool",
        "after-result",
    ] {
        let mut stream = Stream::new(&seed.invitation).unwrap();
        let mut obs = ExecutionObservation::default();
        prepare_mode(mode, &mut stream, &mut obs);
        assert!(!stream.malformed(), "{mode}");
        let frame = if mode == "foreign" {
            String::from_utf8(line(19))
                .unwrap()
                .replace(SESSION, "foreign-session")
                .into_bytes()
        } else {
            line(19)
        };
        let before = obs.clone();
        assert!(
            stream.consume(&frame, &mut obs).unwrap().is_empty(),
            "{mode}"
        );
        assert!(stream.malformed() && obs.observation_gap, "{mode}");
        assert_eq!(obs.result, before.result, "{mode}");
        assert_eq!(
            obs.normalized_event_bytes, before.normalized_event_bytes,
            "{mode}"
        );
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn permission_frame_cannot_complete_a_tool_or_supply_denial_authority() {
    require_case(
        "task_runtime::tests::writer_permission_boundary_cases::permission_frame_cannot_complete_a_tool_or_supply_denial_authority",
    );
    let _serial = serial_case();
    let (_ctx, seed) = seeded("permission-no-authority");
    let mut stream = Stream::new(&seed.invitation).unwrap();
    let mut obs = ExecutionObservation::default();
    prefix(&mut stream, &mut obs, 18);
    let seq = stream.next_seq();
    assert!(stream.consume(&line(19), &mut obs).unwrap().is_empty());
    assert!(!stream.malformed());
    assert_eq!(stream.next_seq(), seq);
    assert_eq!(stream.tools, vec![(None, "toolu_SCRUBBED0002".into())]);
    assert!(stream.denials.is_none());
    assert!(stream.summary().is_none() && obs.result.is_none());
    stream.consume(&line(67), &mut obs).unwrap();
    assert!(stream.malformed() && obs.observation_gap && obs.result.is_none());

    // The displayed name and reason are inert. Only a tool_result closes the
    // obligation, and a result without a denial list cannot disclose a denial.
    let mut ordinary = Stream::new(&seed.invitation).unwrap();
    let mut obs = ExecutionObservation::default();
    prefix(&mut ordinary, &mut obs, 18);
    let renamed = String::from_utf8(line(19))
        .unwrap()
        .replace(r#""tool_name":"Read""#, r#""tool_name":"Write""#);
    ordinary.consume(renamed.as_bytes(), &mut obs).unwrap();
    ordinary.consume(&line(20), &mut obs).unwrap();
    ordinary
        .consume(&result_line(r#""done""#), &mut obs)
        .unwrap();
    assert!(!ordinary.malformed() && obs.result.is_some());
    assert!(ordinary.denials.is_none());

    let mut background = Stream::new_background_for_test(&seed.invitation).unwrap();
    let mut obs = ExecutionObservation::default();
    background.consume(&init_line(), &mut obs).unwrap();
    assert!(!background.malformed());
    background.consume(&line(19), &mut obs).unwrap();
    assert!(background.malformed() && obs.observation_gap);
}
