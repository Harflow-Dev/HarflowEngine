//! Replays the recorded and synthetic Claude streams through the production decoder and compares
//! them with the Python reference outcomes in claude_stream_oracle/expected.jsonl.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::{
    ownership::Id,
    stream_observation::{DiagnosticSource, ResetAt, ResultClass, StreamAccumulator, StreamRecord},
};
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";
/// Deliberate differences from Python, with their ledger rows.
const KNOWN: [(&str, &str); 1] = [(
    "stderr_dotted_i",
    "P-P05B-10: Unicode case folding of a dotless i",
)];

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}
fn folder(name: &str) -> PathBuf {
    [
        fixtures().join(format!("claude_fake_{name}")),
        fixtures().join(name),
        fixtures().join("claude_stream_synthetic").join(name),
    ]
    .into_iter()
    .find(|p| p.join("stdout.jsonl").exists())
    .unwrap_or_else(|| panic!("fixture folder for {name}"))
}
fn physical_lines(data: &[u8]) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = data.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
    let tail = lines.pop().unwrap_or_default();
    for line in &mut lines {
        line.push(b'\n');
    }
    if !tail.is_empty() {
        lines.push(tail);
    }
    lines
}
fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn acc_view(acc: &StreamAccumulator) -> Value {
    let diagnostic = acc.failure_diagnostic.as_ref().map(|d| {
        let mut m = json!({"category": d.category, "reason": d.reason, "source": match d.source {
            DiagnosticSource::Stream(s) => s,
            DiagnosticSource::Stderr => "stderr",
        }});
        match &d.reset_at {
            Some(ResetAt::Number(n)) => m["reset_at"] = parse(&n.0),
            Some(ResetAt::Text(t)) => m["reset_at"] = json!(t),
            None => (),
        }
        m
    });
    let usage = acc.usage.as_ref().map(|u| {
        let mut m = Map::new();
        for (k, v) in &u.tokens {
            m.insert(k.clone(), json!(v));
        }
        for (k, v) in &u.other {
            m.insert(k.clone(), parse(&v.0));
        }
        Value::Object(m)
    });
    let servers = acc
        .mcp_servers
        .as_ref()
        .map(|s| parse(&s.0))
        .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()));
    json!({
        "failure_diagnostic": diagnostic, "session_id": acc.session_id, "summary": acc.summary,
        "is_error": acc.is_error, "num_turns": acc.num_turns, "total_cost_usd": acc.total_cost_usd,
        "observed_model": acc.observed_model.as_ref().map(|m| json!({"model": m.model, "provenance": m.provenance})),
        "usage": usage, "denials": acc.denials.iter().map(|d| parse(&d.body.0)).collect::<Vec<_>>(),
        "mcp_servers": servers, "available_tool_count": acc.available_tool_count,
        "terminal": acc.terminal.as_ref().map(|t| json!({"subtype": t.subtype, "is_error": t.is_error})),
        "saw_final_message": acc.saw_final_message, "unparsable_lines": acc.unparsable_lines,
        "result_count": acc.result_count, "turn_open": acc.turn_open,
        "latest_subtype": acc.latest_result.as_ref().map(|t| t.subtype.clone()),
        "background_open": acc.background_open, "background_details": acc.background_details,
        "error_result_seen": acc.error_result_seen, "denial_result_ids": acc.denial_ids,
    })
}
/// The classification table of `ClaudeStreamPolicy` (hf-backends cannot be a dependency here).
fn status(acc: &StreamAccumulator, exit: Option<i64>) -> &'static str {
    let Some(t) = acc.terminal.as_ref() else {
        return "failed";
    };
    if acc.failure_diagnostic.is_some() || acc.background_abandoned {
        return "failed";
    }
    if t.class == ResultClass::TurnCap {
        return "timed_out";
    }
    let failed = acc.is_error == Some(true)
        || t.class != ResultClass::Success
        || acc.turn_open
        || (exit.is_none() && !acc.background_open.is_empty())
        || exit.is_some_and(|c| c != 0);
    if failed { "failed" } else { "completed" }
}
fn continuation(acc: &StreamAccumulator, exit: Option<i64>) -> Option<&'static str> {
    let capped = acc
        .terminal
        .as_ref()
        .is_some_and(|t| t.class == ResultClass::TurnCap);
    (exit == Some(0)
        && capped
        && acc.failure_diagnostic.is_none()
        && acc.denials.is_empty()
        && !acc.background_abandoned
        && acc.background_open.is_empty()
        && !acc.turn_open)
        .then_some("turn_cap")
}
struct Run {
    acc: StreamAccumulator,
    events: Vec<Value>,
    decoder: ClaudeStreamDecoder,
    faulted: bool,
    fault_line: Option<usize>,
}
fn replay(dir: &Path) -> Run {
    let mut decoder = ClaudeStreamDecoder::new(Id::new(ATTEMPT.into()).unwrap());
    let mut acc = StreamAccumulator::default();
    let mut events = Vec::new();
    let mut faulted = false;
    let mut fault_line = None;
    let stdout = fs::read(dir.join("stdout.jsonl")).unwrap();
    for (number, raw) in physical_lines(&stdout).iter().enumerate() {
        let line = raw.strip_suffix(b"\n").unwrap_or(raw);
        match decoder.decode(line) {
            Ok(decoded) => {
                let mut staged = acc.clone();
                for record in decoded.stream.clone() {
                    staged.apply(record);
                }
                for event in decoder.project(&decoded, &staged) {
                    events.push(json!({"line": number, "event": event}));
                }
                acc = staged;
                decoder.commit();
            }
            Err(LineFault::Malformed) => {
                decoder.rollback();
                faulted = true;
                fault_line = Some(number);
                break;
            }
        }
    }
    if let Ok(stderr) = fs::read(dir.join("stderr.txt")) {
        for raw in physical_lines(&stderr) {
            let text = String::from_utf8_lossy(&raw)
                .trim_end_matches('\n')
                .to_owned();
            if !text.trim().is_empty()
                && let Some(d) = decoder.stderr_line(&text)
            {
                acc.apply(StreamRecord::Diagnostic(d));
            }
        }
    }
    Run {
        acc,
        events,
        decoder,
        faulted,
        fault_line,
    }
}
fn assert_tool_event_shape_refusal(run: &Run, dir: &Path, exit: Option<i64>) {
    // P-P05B-9: a numeric tool-use ID cannot supply correlation evidence.
    assert!(
        run.faulted,
        "tool_event_shapes: nonstring tool ID must fault"
    );
    assert_eq!(
        run.fault_line,
        Some(1),
        "tool_event_shapes: exact malformed line"
    );
    let lines = physical_lines(&fs::read(dir.join("stdout.jsonl")).unwrap());
    let malformed = parse(std::str::from_utf8(&lines[1]).unwrap());
    assert!(
        malformed["message"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["type"] == "tool_use" && block["id"] == json!(7))
    );
    assert_eq!(run.acc.session_id.as_deref(), Some("s1"));
    assert_eq!(run.acc.result_count, 0);
    assert!(run.acc.terminal.is_none());
    assert_eq!(status(&run.acc, exit), "failed");
    assert_eq!(continuation(&run.acc, exit), None);
}
fn assert_accumulator_matches(name: &str, observed: Value, expected: &Value) {
    if name == "numbers_and_counts" {
        // P-P05B-14: Python retains negative counters; Rust treats them as absent.
        assert_eq!(expected["num_turns"], json!(-2));
        assert_eq!(expected["usage"]["input_tokens"], json!(-5));
        assert_eq!(observed["num_turns"], Value::Null);
        assert!(observed["usage"].get("input_tokens").is_none());
        let mut projected = expected.clone();
        projected["num_turns"] = observed["num_turns"].clone();
        projected["usage"]
            .as_object_mut()
            .unwrap()
            .remove("input_tokens");
        assert_eq!(observed, projected, "{name}: accumulator");
    } else {
        assert_eq!(observed, *expected, "{name}: accumulator");
    }
}
fn expected_events(name: &str, expected: &Value) -> Value {
    let mut projected = expected.clone();
    if name == "numbers_and_counts" {
        // P-P05B-14: project the same two negative counters in the usage event.
        assert_eq!(projected.as_array().unwrap().len(), 1);
        let event = projected[0]["event"].as_object_mut().unwrap();
        assert_eq!(event["kind"], "usage");
        assert_eq!(event["num_turns"], json!(-2));
        assert_eq!(event["usage"]["input_tokens"], json!(-5));
        event.insert("num_turns".into(), Value::Null);
        event["usage"]
            .as_object_mut()
            .unwrap()
            .remove("input_tokens");
    }
    projected
}
#[test]
fn recorded_and_synthetic_streams_match_the_python_reference() {
    let expected =
        fs::read_to_string(fixtures().join("claude_stream_oracle/expected.jsonl")).unwrap();
    let mut checked = 0;
    for entry in expected.lines().map(parse) {
        let name = entry["fixture"].as_str().unwrap();
        let dir = folder(name);
        let run = replay(&dir);
        let exit = entry["exit_code"].as_i64();
        if entry["acc"]["result_count"].as_u64().unwrap_or(0) > 1 {
            assert!(run.faulted, "{name}: a second result must be malformed");
            continue;
        }
        if name == "tool_event_shapes" {
            assert_tool_event_shape_refusal(&run, &dir, exit);
            checked += 1;
            continue;
        }
        assert!(!run.faulted, "{name}: decoding must not fault");
        if let Some((_, why)) = KNOWN.iter().find(|(n, _)| *n == name) {
            eprintln!("known divergence {name}: {why}");
            continue;
        }
        let observed_acc = acc_view(&run.acc);
        assert_accumulator_matches(name, observed_acc, &entry["acc"]);
        let expected_events = expected_events(name, &entry["events"]);
        assert_eq!(
            Value::Array(run.events.clone()),
            expected_events,
            "{name}: events"
        );
        assert_eq!(
            json!(run.decoder.claude_code_version()),
            entry["claude_code_version"],
            "{name}: version"
        );
        let classified = run.decoder.classified_denials(&["git commit", "git push"]);
        assert_eq!(
            Value::Array(classified.clone()),
            entry["classified_denials"],
            "{name}: classified denials"
        );
        assert_eq!(
            json!(hf_interfaces::claude_ndjson::categories(&classified)),
            entry["denial_categories"],
            "{name}: categories"
        );
        assert_eq!(
            json!(status(&run.acc, exit)),
            entry["status"],
            "{name}: status"
        );
        assert_eq!(
            json!(continuation(&run.acc, exit)),
            entry["continuation_reason"],
            "{name}: continuation"
        );
        checked += 1;
    }
    assert!(checked > 30, "only {checked} fixtures compared");
}
