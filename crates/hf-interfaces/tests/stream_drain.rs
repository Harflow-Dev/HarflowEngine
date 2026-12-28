#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::LineFault;
use hf_domain::stream_observation::{
    DiagnosticSource, FailureDiagnostic, StreamAccumulator, StreamRecord, TurnRecord,
};
use hf_interfaces::stream_drain::{LineParser, Projected, StreamDrain};
use serde_json::{Value, json};

#[derive(Default)]
struct Parser;

impl LineParser for Parser {
    fn event(
        &mut self,
        event: &Value,
        facts: &mut StreamAccumulator,
    ) -> Result<Projected, LineFault> {
        if event["fault"] == true {
            return Err(LineFault::Malformed);
        }
        if let Some(diagnostic) = event["diagnostic"].as_str() {
            self.stderr(diagnostic, facts);
        }
        Ok(Projected {
            events: vec![event.clone()],
            omitted: 0,
        })
    }

    fn stderr(&mut self, line: &str, facts: &mut StreamAccumulator) {
        facts.apply(StreamRecord::Notice(line.to_owned()));
        let diagnostic = FailureDiagnostic {
            category: if line == "quota" {
                "usage_limit"
            } else {
                "provider_error"
            },
            reason: "test diagnostic",
            source: DiagnosticSource::Stderr,
            reset_at: None,
        };
        facts.apply(if line == "quota" {
            StreamRecord::Turn(TurnRecord::QuotaConfirmed(diagnostic))
        } else {
            StreamRecord::Diagnostic(diagnostic)
        });
    }
}

#[test]
fn framing_survives_every_split_and_finishes_the_tail() {
    let bytes = "{\"x\":\"é\"}\r\n \t\n{\"tail\":true}".as_bytes();
    for split in 0..=bytes.len() {
        let mut drain = StreamDrain::<Parser>::default();
        let mut lines = Vec::new();
        for mut chunk in [&bytes[..split], &bytes[split..]] {
            while !chunk.is_empty() {
                let (used, line) = drain.feed(chunk);
                assert!(used > 0);
                if let Some(line) = line {
                    assert_eq!(used, chunk.iter().position(|&b| b == b'\n').unwrap() + 1);
                    lines.push(line);
                }
                chunk = &chunk[used..];
            }
        }
        assert_eq!(lines.len(), 2);
        lines.push(drain.finish().unwrap());
        assert!(drain.finish().is_none());
        let ends = [12, 15, bytes.len()];
        let starts = [0, 12, 15];
        for ((line, start), end) in lines.iter().zip(starts).zip(ends) {
            assert_eq!(line.range, start as u64..end as u64);
            assert_eq!(line.bytes, bytes[start..end]);
        }
        assert_eq!(lines[0].events, [json!({"x":"é"})]);
        assert!(lines[1].events.is_empty());
        assert_eq!(lines[2].events, [json!({"tail":true})]);
        assert_eq!(drain.facts().unparsable_lines, 0);
    }
}

#[test]
fn exact_limit_is_accepted_and_an_oversized_line_is_counted_once() {
    const LIMIT: usize = 8 << 20;
    let mut drain = StreamDrain::<Parser>::default();
    let mut bytes = vec![b' '; LIMIT - 2];
    bytes.extend(b"{}\n");
    let (used, line) = drain.feed(&bytes);
    assert_eq!(used, LIMIT + 1);
    assert_eq!(line.unwrap().events, [json!({})]);
    assert_eq!(drain.feed(&bytes[..LIMIT - 2]).0, LIMIT - 2);
    let (used, line) = drain.feed(b"{} \n{\"x\":\"\xff\"}\n");
    assert_eq!(used, 4);
    assert_eq!(
        line.unwrap().range,
        (LIMIT + 1) as u64..(2 * LIMIT + 3) as u64
    );
    assert_eq!(drain.facts().unparsable_lines, 1);
    let (_, line) = drain.feed(b"{\"x\":\"\xff\"}\n");
    assert_eq!(line.unwrap().events, [json!({"x":"�"})]);
    assert_eq!(drain.facts().unparsable_lines, 1);
}

#[test]
fn fault_stops_stdout_but_stderr_can_still_upgrade_a_diagnostic() {
    let mut drain = StreamDrain::<Parser>::default();
    let first = b"{\"diagnostic\":\"provider\"}\n";
    assert!(drain.feed(first).1.unwrap().diagnostic);
    assert!(!drain.feed(first).1.unwrap().diagnostic);
    let fault = b"{\"fault\":true}\n";
    assert!(drain.feed(fault).1.is_none());
    let start = (2 * first.len()) as u64;
    assert_eq!(drain.fault(), Some(start..start + fault.len() as u64));
    assert_eq!(drain.facts().is_error, Some(true));
    let (used, ignored) = drain.feed(b"{}\n{}\n");
    assert_eq!(used, 6);
    assert!(ignored.is_none());
    assert!(drain.finish().is_none());
    assert!(drain.feed_stderr_line("quota"));
    assert!(!drain.feed_stderr_line("quota"));
    assert_eq!(
        drain.facts().failure_diagnostic.as_ref().unwrap().category,
        "usage_limit"
    );
    assert_eq!(drain.facts().notices.last().unwrap(), "quota");
}

#[test]
fn a_broken_object_faults_when_the_tail_is_finished() {
    let mut drain = StreamDrain::<Parser>::default();
    assert!(drain.feed(b"{\"x\":").1.is_none());
    assert!(drain.fault().is_none());
    assert!(drain.finish().is_none());
    assert_eq!(drain.fault(), Some(0..5));
    assert_eq!(drain.facts().is_error, Some(true));
}

#[test]
fn stdout_marks_an_upgrade_only_when_the_diagnostic_changes() {
    let mut drain = StreamDrain::<Parser>::default();
    for (line, changed) in [
        (b"{\"diagnostic\":\"provider\"}\n".as_slice(), true),
        (b"{\"diagnostic\":\"quota\"}\n".as_slice(), true),
        (b"{\"diagnostic\":\"quota\"}\n".as_slice(), false),
    ] {
        assert_eq!(drain.feed(line).1.unwrap().diagnostic, changed);
    }
}
