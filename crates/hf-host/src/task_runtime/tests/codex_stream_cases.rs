use crate::task_runtime::{agent_stream::AgentStream, codex_stream::CodexStream};
use hf_domain::{
    launch_options::LaunchBackend, ownership::Id, process::ProcessExit,
    task_lifecycle::ExecutionObservation, task_read::TaskId,
};

pub(super) const SESSION: &str = "00000000-0000-4000-8000-000000000001";
pub(super) const MESSAGE: &str = "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"id\":\"message\",\"text\":\"Done.\"}}\n";
pub(super) const TERMINAL: &str = "{\"type\":\"turn.completed\",\"usage\":{}}\n";
pub(super) const STDERR_QUOTA: &[u8] = b"error: usage_limit_reached";

pub(super) fn session(id: &str) -> String {
    format!("{{\"type\":\"thread.started\",\"thread_id\":\"{id}\"}}\n")
}

pub(super) fn quota(kind: &str) -> String {
    format!("{{\"type\":\"{kind}\",\"error\":{{\"code\":\"usage_limit_reached\"}}}}\n")
}

pub(super) fn stream() -> AgentStream {
    let mut stream = AgentStream::Codex(Box::new(CodexStream::new(
        TaskId::new(SESSION.into()).unwrap(),
        Id::new("00000000000040008000000000000002".into()).unwrap(),
    )));
    stream.set_next_seq(2);
    stream
}

pub(super) fn codex(stream: &AgentStream) -> &CodexStream {
    let AgentStream::Codex(stream) = stream else {
        panic!("Codex stream required")
    };
    stream
}

#[test]
fn synthetic_replays_cover_reconnect_and_terminal_outcomes() {
    for (lines, exit, want, witness) in [
        (vec![MESSAGE, TERMINAL], 0, "completed", true),
        (
            vec![
                "{\"type\":\"error\",\"message\":\"Reconnecting\"}\n",
                MESSAGE,
                TERMINAL,
            ],
            0,
            "completed",
            true,
        ),
        (
            vec![MESSAGE, TERMINAL, "{\"type\":\"turn.failed\"}\n"],
            0,
            "failed",
            true,
        ),
        (vec![TERMINAL], 0, "failed", true),
        (vec![MESSAGE, TERMINAL], 1, "failed", true),
        (
            vec![MESSAGE, "{\"type\":\"turn.failed\"}\n"],
            0,
            "failed",
            false,
        ),
        (
            vec![MESSAGE, TERMINAL, "{\"type\":{}}\n"],
            0,
            "failed",
            true,
        ),
        (vec![MESSAGE, "log line\n", TERMINAL], 0, "completed", true),
    ] {
        let mut stream = stream();
        let mut observation = ExecutionObservation::default();
        let input = [session(SESSION), lines.concat()].concat();
        for chunk in input.as_bytes().chunks(11) {
            stream.consume(chunk, &mut observation).unwrap();
        }
        stream.finish();
        assert_eq!(
            codex(&stream)
                .status(ProcessExit::Code(exit), false, false, None)
                .unwrap(),
            want
        );
        assert_eq!(observation.result.is_some(), witness);
        assert_eq!(codex(&stream).session.as_ref().unwrap().as_str(), SESSION);
        assert_eq!(
            stream.summary().map(|(text, _)| text),
            (witness && !stream.malformed() && lines.contains(&MESSAGE)).then_some("Done.")
        );
        assert!(!stream.close_input());
    }
}

#[test]
fn first_session_is_reported_once_even_if_split_invalid_or_omitted() {
    for first in [SESSION, "opaque-id"] {
        let mut stream = stream();
        let mut observation = ExecutionObservation::default();
        let line = session(first);
        let (a, b) = line.as_bytes().split_at(12);
        assert!(stream.consume(a, &mut observation).unwrap().is_empty());
        let events = stream.consume(b, &mut observation).unwrap();
        assert_eq!(
            (events[0].seq, events[0].kind.as_str()),
            (2, "task_started")
        );
        let body = std::str::from_utf8(&events[0].body).unwrap();
        let field = if first == SESSION {
            format!("\"session_id\":\"{SESSION}\"")
        } else {
            "\"session_id\":null".into()
        };
        assert!(body.contains(&field));
        assert!(
            stream
                .consume(
                    session("00000000-0000-4000-8000-000000000003").as_bytes(),
                    &mut observation
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            codex(&stream).session.as_ref().map(|id| id.as_str()),
            (first == SESSION).then_some(SESSION)
        );
    }
    let mut stream = stream();
    let mut observation = ExecutionObservation::default();
    let bytes = [MESSAGE.repeat(64), session(SESSION)].concat();
    assert_eq!(
        stream
            .consume(bytes.as_bytes(), &mut observation)
            .unwrap()
            .len(),
        64
    );
    assert_eq!(observation.omitted_events, 1);
    assert!(observation.observation_gap);
    assert_eq!(codex(&stream).session.as_ref().unwrap().as_str(), SESSION);
}

#[test]
fn incomplete_tails_capture_loss_and_eof_stderr_have_distinct_effects() {
    let oversized = vec![b' '; (8 << 20) + 1];
    let mut nonblank = oversized.clone();
    nonblank[8 << 20] = b'x';
    for (prefix, tail, malformed) in [
        (&b""[..], &b" \t\r"[..], false),
        (&b""[..], &b"{\"type\":\"turn.failed\"}"[..], true),
        (&b""[..], &oversized, false),
        (&b""[..], &nonblank, true),
        (&b"x"[..], &oversized, true),
    ] {
        let mut stream = stream();
        let mut observation = ExecutionObservation::default();
        stream
            .consume([MESSAGE, TERMINAL].concat().as_bytes(), &mut observation)
            .unwrap();
        stream.consume(prefix, &mut observation).unwrap();
        stream.consume(tail, &mut observation).unwrap();
        stream.finish();
        assert_eq!(stream.malformed(), malformed);
        assert_eq!(
            codex(&stream)
                .status(ProcessExit::Code(0), false, false, None)
                .unwrap(),
            if malformed { "failed" } else { "completed" }
        );
        assert_eq!(
            codex(&stream)
                .status(ProcessExit::Code(0), false, true, None)
                .unwrap(),
            "failed"
        );
        assert_eq!(
            codex(&stream)
                .status(ProcessExit::Code(0), true, true, None)
                .unwrap(),
            "cancelled"
        );
    }

    let mut scanner =
        crate::task_runtime::stderr_diagnostic::StderrScanner::for_backend(LaunchBackend::Codex);
    scanner.feed(0, STDERR_QUOTA);
    assert!(scanner.diagnostic().is_none());
    scanner.finish(STDERR_QUOTA.len() as u64);
    assert!(scanner.diagnostic().is_some());
    let mut stream = stream();
    let mut observation = ExecutionObservation::default();
    stream
        .consume(
            [MESSAGE.repeat(65), TERMINAL.into()].concat().as_bytes(),
            &mut observation,
        )
        .unwrap();
    assert!(observation.observation_gap);
    assert_eq!(
        codex(&stream)
            .status(
                ProcessExit::Code(0),
                false,
                false,
                scanner.status_diagnostic()
            )
            .unwrap(),
        "failed"
    );
}

#[test]
fn per_line_omissions_and_oversized_diagnostics_are_bounded() {
    let changes = (0..1025)
        .map(|i| format!("{{\"path\":\"file-{i}\",\"kind\":\"update\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    let line = format!(
        "{{\"type\":\"item.started\",\"item\":{{\"type\":\"file_change\",\"id\":\"change\",\"changes\":[{changes}]}}}}\n"
    );
    let mut stream = stream();
    let mut observation = ExecutionObservation::default();
    let line_at_limit = line.replacen(",{\"path\":\"file-1024\",\"kind\":\"update\"}", "", 1);
    let events = stream
        .consume(line_at_limit.as_bytes(), &mut observation)
        .unwrap();
    assert_eq!(events.len(), 64);
    assert_eq!(observation.omitted_events, 960);
    let mut over_limit = ExecutionObservation::default();
    stream.consume(line.as_bytes(), &mut over_limit).unwrap();
    assert_eq!(over_limit.omitted_events, 961);
    assert!(observation.observation_gap);

    let mut line = quota("turn.failed");
    line.insert_str(line.len() - 1, &" ".repeat(1 << 20));
    stream.consume(line.as_bytes(), &mut observation).unwrap();
    assert!(stream.take_diagnostic().is_none());
    assert_eq!(
        codex(&stream)
            .status(ProcessExit::Code(0), false, false, None)
            .unwrap(),
        "failed"
    );
}

#[test]
fn oversized_stderr_classifies_without_capture_evidence() {
    use crate::task_runtime::stderr_diagnostic::StderrScanner;
    for ending in [b"\n".as_slice(), b"".as_slice()] {
        let bytes = [STDERR_QUOTA, &vec![b' '; 65_536], ending].concat();
        let mut scanner = StderrScanner::for_backend(LaunchBackend::Codex);
        scanner.feed(0, &bytes);
        scanner.finish(bytes.len() as u64);
        assert!(scanner.diagnostic().is_none());
        assert!(scanner.digest().is_none());

        let mut stream = stream();
        stream
            .consume(
                [MESSAGE, TERMINAL].concat().as_bytes(),
                &mut ExecutionObservation::default(),
            )
            .unwrap();
        stream.finish();
        assert_eq!(
            codex(&stream)
                .status(
                    ProcessExit::Code(0),
                    false,
                    false,
                    scanner.status_diagnostic()
                )
                .unwrap(),
            "failed",
        );
    }
}
