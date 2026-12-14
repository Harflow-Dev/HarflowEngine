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
}
fn replay(dir: &Path) -> Run {
    let mut decoder = ClaudeStreamDecoder::new(Id::new(ATTEMPT.into()).unwrap());
    let mut acc = StreamAccumulator::default();
    let mut events = Vec::new();
    let mut faulted = false;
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
    }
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
        assert!(!run.faulted, "{name}: decoding must not fault");
        if let Some((_, why)) = KNOWN.iter().find(|(n, _)| *n == name) {
            eprintln!("known divergence {name}: {why}");
            continue;
        }
        assert_eq!(acc_view(&run.acc), entry["acc"], "{name}: accumulator");
        assert_eq!(
            Value::Array(run.events.clone()),
            entry["events"],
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
