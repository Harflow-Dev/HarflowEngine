use super::codex_stream_cases::{codex, stream};
use hf_domain::{process::ProcessExit, task_lifecycle::ExecutionObservation};
use std::{fs, path::Path};

type Recording = (
    &'static str,
    ProcessExit,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
);

const RECORDINGS: &[Recording] = &[
    ("bad_flag.jsonl", ProcessExit::Code(2), "failed", None, None),
    (
        "bad_model.jsonl",
        ProcessExit::Code(1),
        "failed",
        Some("00000000-0000-4000-8000-000000000001"),
        None,
    ),
    (
        "bad_schema.jsonl",
        ProcessExit::Code(1),
        "failed",
        Some("00000000-0000-4000-8000-000000000002"),
        None,
    ),
    (
        "home_path_only.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000003"),
        Some("ok."),
    ),
    (
        "minimal_env.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000004"),
        Some("ok"),
    ),
    (
        "network_recovers.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000005"),
        Some("ok."),
    ),
    (
        "no_network.jsonl",
        ProcessExit::Signal(9),
        "failed",
        Some("00000000-0000-4000-8000-000000000006"),
        None,
    ),
    (
        "persisted_start.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000007"),
        Some("ok"),
    ),
    (
        "resume_known_id.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000007"),
        Some("PELICAN"),
    ),
    (
        "resume_unknown_id.jsonl",
        ProcessExit::Code(1),
        "failed",
        None,
        None,
    ),
    (
        "resume_unknown_name.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000008"),
        Some("ok"),
    ),
    (
        "sigint_mid_turn.jsonl",
        ProcessExit::Code(1),
        "failed",
        Some("00000000-0000-4000-8000-000000000009"),
        None,
    ),
    (
        "sigterm_mid_turn.jsonl",
        ProcessExit::Code(1),
        "failed",
        Some("00000000-0000-4000-8000-000000000010"),
        None,
    ),
    (
        "success.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000011"),
        Some("ok"),
    ),
    (
        "tool_fails_stderr.jsonl",
        ProcessExit::Code(0),
        "completed",
        Some("00000000-0000-4000-8000-000000000012"),
        Some("ok"),
    ),
];

#[test]
fn recorded_transcripts_replay_through_the_writer_stream() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex_real_runs");
    for &(file, exit, status, session, summary) in RECORDINGS {
        let mut stream = stream();
        let mut observation = ExecutionObservation::default();
        for bytes in fs::read(path.join(file)).unwrap().chunks(127) {
            stream.consume(bytes, &mut observation).unwrap();
        }
        stream.finish();
        assert_eq!(
            codex(&stream).status(exit, false, false, None).unwrap(),
            status,
            "{file}"
        );
        assert_eq!(
            codex(&stream).session.as_ref().map(|id| id.as_str()),
            session,
            "{file}"
        );
        assert_eq!(stream.summary().map(|(text, _)| text), summary, "{file}");
    }
}
