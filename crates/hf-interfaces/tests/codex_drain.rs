#![allow(clippy::unwrap_used)]

use hf_domain::stream_observation::{DiagnosticSource, StreamAccumulator};
use hf_interfaces::codex_ndjson::{CodexDrain, DrainedLine};
use serde_json::{Value, json};

const LIMIT: usize = 8 * 1024 * 1024;
const SESSION: &[u8] = b"{\"type\":\"thread.started\",\"thread_id\":\"session\"}\n";

fn pending(drain: &mut CodexDrain, bytes: &[u8]) {
    let (used, line) = drain.feed(bytes);
    assert_eq!(used, bytes.len());
    assert!(line.is_none());
}

fn capture(drain: &mut CodexDrain, bytes: &[u8], used: usize) -> DrainedLine {
    let (actual, line) = drain.feed(bytes);
    assert_eq!(actual, used);
    line.unwrap()
}

fn check(
    line: DrainedLine,
    start: usize,
    end: usize,
    bytes: &[u8],
    events: &[Value],
    diagnostic: bool,
) {
    assert_eq!(line.range, start as u64..end as u64);
    assert!(
        line.bytes == bytes,
        "raw bytes differ ({} vs {} bytes)",
        line.bytes.len(),
        bytes.len()
    );
    assert_eq!(line.events, events);
    assert_eq!(line.omitted, 0);
    assert_eq!(line.diagnostic, diagnostic);
}

fn notice(text: &str) -> Value {
    json!({"kind":"notice", "text":text})
}

#[test]
fn accepts_exact_limit_with_or_without_newline() {
    let mut raw = SESSION[..SESSION.len() - 1].to_vec();
    raw.resize(LIMIT - 1, b' ');
    raw.push(b'\r');
    for terminated in [false, true] {
        let mut drain = CodexDrain::default();
        let mut bytes = raw.clone();
        if terminated {
            bytes.push(b'\n');
        }
        let split = LIMIT / 2;
        pending(&mut drain, &bytes[..split]);
        let line = if terminated {
            capture(&mut drain, &bytes[split..], bytes.len() - split)
        } else {
            pending(&mut drain, &bytes[split..]);
            drain.finish().unwrap()
        };
        check(line, 0, bytes.len(), &bytes, &[], false);
        assert_eq!(drain.facts().session_id.as_deref(), Some("session"));
        assert_eq!(drain.facts().unparsable_lines, 0);
        assert_eq!(drain.fault(), None);
        assert!(drain.finish().is_none());
    }
}

#[test]
fn discards_one_byte_over_limit_once_and_recovers() {
    let prefix = vec![b' '; LIMIT];
    for terminated in [false, true] {
        let mut drain = CodexDrain::default();
        pending(&mut drain, &prefix);
        let line = if terminated {
            let remaining = [b"\r\n", SESSION].concat();
            capture(&mut drain, &remaining, 2)
        } else {
            pending(&mut drain, b"\r");
            drain.finish().unwrap()
        };
        let end = LIMIT + 1 + usize::from(terminated);
        check(line, 0, end, b"", &[], false);
        assert_eq!(drain.facts().unparsable_lines, 1);
        assert_eq!(drain.facts().session_id, None);
        if terminated {
            let line = capture(&mut drain, SESSION, SESSION.len());
            check(line, end, end + SESSION.len(), SESSION, &[], false);
            assert_eq!(drain.facts().session_id.as_deref(), Some("session"));
        }
        assert_eq!(drain.facts().unparsable_lines, 1);
        assert_eq!(drain.fault(), None);
        assert!(drain.finish().is_none());
    }
}

#[test]
fn preserves_ranges_and_discards_an_oversized_lines_valid_error_tail() {
    let mut drain = CodexDrain::default();
    pending(&mut drain, b"");
    let first = [b"\n\r\n", SESSION].concat();
    check(capture(&mut drain, &first, 1), 0, 1, b"\n", &[], false);
    check(
        capture(&mut drain, &first[1..], 2),
        1,
        3,
        b"\r\n",
        &[],
        false,
    );
    let start = first.len();
    check(
        capture(&mut drain, &first[3..], SESSION.len()),
        3,
        start,
        SESSION,
        &[],
        false,
    );
    assert_eq!(drain.facts().session_id.as_deref(), Some("session"));

    pending(&mut drain, &vec![b' '; LIMIT + 1]);
    let tail = b"{\"type\":\"error\",\"message\":\"discarded\"}\n";
    let end = start + LIMIT + 1 + tail.len();
    check(
        capture(&mut drain, tail, tail.len()),
        start,
        end,
        b"",
        &[],
        false,
    );
    assert_eq!(drain.facts().unparsable_lines, 1);
    assert!(drain.facts().notices.is_empty());
    assert_eq!(drain.facts().terminal, None);

    let ordinary = b"{\"type\":\"error\",\"message\":\"kept\"}\r\n";
    check(
        capture(&mut drain, ordinary, ordinary.len()),
        end,
        end + ordinary.len(),
        ordinary,
        &[notice("kept")],
        false,
    );
    assert_eq!(drain.facts().notices, ["kept"]);
    assert_eq!(drain.fault(), None);
    assert!(drain.finish().is_none());
}

#[test]
fn malformed_line_fault_is_final_with_or_without_newline() {
    for terminated in [false, true] {
        let mut drain = CodexDrain::default();
        capture(&mut drain, SESSION, SESSION.len());
        let before = drain.facts().clone();
        let malformed = if terminated { b"{\n".as_slice() } else { b"{" };
        if terminated {
            let combined = [malformed, SESSION].concat();
            let (used, line) = drain.feed(&combined);
            assert_eq!(used, malformed.len());
            assert!(line.is_none());
            pending(&mut drain, &combined[used..]);
        } else {
            pending(&mut drain, malformed);
            assert_eq!(drain.fault(), None);
            assert!(drain.finish().is_none());
        }
        let range = SESSION.len() as u64..(SESSION.len() + malformed.len()) as u64;
        assert_eq!(drain.fault(), Some(range.clone()));
        pending(
            &mut drain,
            b"{\"type\":\"error\",\"message\":\"ignored\"}\n",
        );
        assert!(drain.finish().is_none());
        assert_eq!(drain.fault(), Some(range));
        assert_eq!(drain.facts(), &before);
    }
}

#[test]
fn marks_only_the_first_failure_diagnostic() {
    let mut drain = CodexDrain::default();
    let first = b"{\"type\":\"error\",\"message\":\"first\",\"error\":{\"code\":\"usage_limit_reached\"}}\n";
    let second = b"{\"type\":\"turn.failed\",\"message\":\"second\",\"error\":{\"code\":\"usage_limit_reached\"}}\n";
    check(
        capture(&mut drain, first, first.len()),
        0,
        first.len(),
        first,
        &[notice("first")],
        true,
    );
    let diagnostic = drain.facts().failure_diagnostic.clone().unwrap();
    assert_eq!(diagnostic.source, DiagnosticSource::Stream("stream:error"));
    assert_eq!(diagnostic.category, "usage_limit");
    check(
        capture(&mut drain, second, second.len()),
        first.len(),
        first.len() + second.len(),
        second,
        &[notice("second")],
        false,
    );
    assert_eq!(drain.facts().failure_diagnostic.as_ref(), Some(&diagnostic));
}

#[test]
fn finishes_valid_unterminated_line_with_split_utf8() {
    let mut drain = CodexDrain::default();
    let raw = r#"{"type":"error","message":"café"}"#;
    let split = raw.find('é').unwrap() + 1;
    pending(&mut drain, &raw.as_bytes()[..split]);
    pending(&mut drain, b"");
    pending(&mut drain, &raw.as_bytes()[split..]);
    assert_eq!(drain.facts(), &StreamAccumulator::default());
    check(
        drain.finish().unwrap(),
        0,
        raw.len(),
        raw.as_bytes(),
        &[notice("café")],
        false,
    );
    assert_eq!(drain.facts().notices, ["café"]);
    assert_eq!(drain.fault(), None);
    assert!(drain.finish().is_none());
}
