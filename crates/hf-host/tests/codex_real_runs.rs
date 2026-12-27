#![allow(clippy::expect_used, clippy::unwrap_used)]

use hf_application::backend_stream::{StreamDecoder, settle_status};
use hf_backends::codex::CodexStreamPolicy;
use hf_domain::stream_observation::{ExitObservation, StreamAccumulator, TerminalStatus};
use hf_interfaces::codex_ndjson::CodexStreamDecoder;

fn replay(stdout: &str) -> StreamAccumulator {
    let mut decoder = CodexStreamDecoder::default();
    let mut acc = StreamAccumulator::default();
    for line in stdout.lines() {
        let records = decoder.line(line.as_bytes()).expect("recorded stdout line");
        decoder.commit();
        for record in records {
            acc.apply(record);
        }
    }
    acc
}

use ExitObservation::{Code, Signal};
use TerminalStatus::{Completed, Failed};

const RECORDINGS: [(&str, &str, ExitObservation, TerminalStatus); 15] = [
    (
        "success",
        include_str!("fixtures/codex_real_runs/success.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "bad_model",
        include_str!("fixtures/codex_real_runs/bad_model.jsonl"),
        Code(1),
        Failed,
    ),
    (
        "bad_schema",
        include_str!("fixtures/codex_real_runs/bad_schema.jsonl"),
        Code(1),
        Failed,
    ),
    (
        "bad_flag",
        include_str!("fixtures/codex_real_runs/bad_flag.jsonl"),
        Code(2),
        Failed,
    ),
    (
        "resume_unknown_id",
        include_str!("fixtures/codex_real_runs/resume_unknown_id.jsonl"),
        Code(1),
        Failed,
    ),
    (
        "resume_unknown_name",
        include_str!("fixtures/codex_real_runs/resume_unknown_name.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "no_network",
        include_str!("fixtures/codex_real_runs/no_network.jsonl"),
        Signal(9),
        Failed,
    ),
    (
        "tool_fails_stderr",
        include_str!("fixtures/codex_real_runs/tool_fails_stderr.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "sigint_mid_turn",
        include_str!("fixtures/codex_real_runs/sigint_mid_turn.jsonl"),
        Code(1),
        Failed,
    ),
    (
        "sigterm_mid_turn",
        include_str!("fixtures/codex_real_runs/sigterm_mid_turn.jsonl"),
        Code(1),
        Failed,
    ),
    (
        "network_recovers",
        include_str!("fixtures/codex_real_runs/network_recovers.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "minimal_env",
        include_str!("fixtures/codex_real_runs/minimal_env.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "home_path_only",
        include_str!("fixtures/codex_real_runs/home_path_only.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "persisted_start",
        include_str!("fixtures/codex_real_runs/persisted_start.jsonl"),
        Code(0),
        Completed,
    ),
    (
        "resume_known_id",
        include_str!("fixtures/codex_real_runs/resume_known_id.jsonl"),
        Code(0),
        Completed,
    ),
];

#[test]
fn recorded_stdout_settles_by_completion_rule() {
    for (name, stdout, exit, expected) in RECORDINGS {
        assert_eq!(
            settle_status(&CodexStreamPolicy, &replay(stdout), exit, false, false),
            expected,
            "{name}"
        );
    }
}

const ANSWER: &str = r#"{"type":"item.completed","item":{"type":"agent_message","text":"answer","phase":"commentary"}}"#;
const COMPLETED: &str = r#"{"type":"turn.completed"}"#;
const ERROR: &str = r#"{"type":"error","message":"provider error"}"#;
const FAILED: &str = r#"{"type":"turn.failed","error":{"message":"provider error"}}"#;
const USAGE_LIMIT: &str = r#"{"type":"error","error":{"code":"usage_limit_reached"}}"#;

#[test]
fn completion_requires_the_latest_terminal_and_no_permanent_failure() {
    let cases: &[(&[&str], TerminalStatus)] = &[
        (&[ERROR, COMPLETED], Completed),
        (&[COMPLETED, ERROR], Failed),
        (&[COMPLETED, ERROR, COMPLETED], Completed),
        (&[FAILED, COMPLETED], Failed),
        (&[FAILED, ERROR, COMPLETED], Failed),
        (&[USAGE_LIMIT, COMPLETED], Failed),
        (&[], Failed),
    ];
    for (events, expected) in cases {
        let stdout = std::iter::once(ANSWER)
            .chain(events.iter().copied())
            .collect::<Vec<_>>()
            .join("\n");
        let acc = replay(&stdout);
        assert!(acc.saw_final_message, "{events:?}");
        assert_eq!(
            settle_status(
                &CodexStreamPolicy,
                &acc,
                ExitObservation::Code(0),
                false,
                false
            ),
            *expected,
            "{events:?}"
        );
    }
}
