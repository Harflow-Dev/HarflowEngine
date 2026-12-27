#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::{
    BackendStreamPolicy, LineFault, StreamDecoder, settle_status,
};
use hf_backends::codex::CodexStreamPolicy;
use hf_domain::stream_observation::{
    DiagnosticSource, ExitObservation, ResetAt, StreamAccumulator, StreamRecord,
};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_interfaces::{codex_ndjson::CodexStreamDecoder, workflow::json_text::parse};
use std::collections::BTreeSet;

#[path = "codex_stream_oracle/completion.rs"]
mod completion;

use completion::{RuleChanges, apply_completion_rule};

const CASES: &str = include_str!("fixtures/codex_stream_oracle/cases.json");
const EXITS: [ExitObservation; 4] = [
    ExitObservation::Code(0),
    ExitObservation::Code(1),
    ExitObservation::Signal(15),
    ExitObservation::Unobserved,
];

#[derive(Clone, Copy)]
enum Difference {
    FaultBeforeMessage,
    FaultAfterAnswer,
    SessionFallsThrough,
    NoticeCount(usize),
    NoticeLength(usize),
    TerminalLength(usize),
    OversizedUsage(&'static str),
}

use Difference::*;

const DIFFERENCES: &[(&str, Difference)] = &[
    ("app_method", FaultBeforeMessage),
    ("app_result", FaultBeforeMessage),
    ("app_error", FaultBeforeMessage),
    ("error_nan", FaultAfterAnswer),
    ("error_infinity", FaultAfterAnswer),
    ("error_overflow", FaultAfterAnswer),
    ("error_surrogate", FaultAfterAnswer),
    ("error_nested", FaultAfterAnswer),
    ("truncated_object", FaultAfterAnswer),
    ("array_512", FaultAfterAnswer),
    ("array_nan_511", FaultAfterAnswer),
    ("log_512_openers", FaultAfterAnswer),
    ("object_128", FaultAfterAnswer),
    ("harmless_surrogate", FaultBeforeMessage),
    ("session_control", SessionFallsThrough),
    ("session_length", SessionFallsThrough),
    ("notice_count", NoticeCount(100)),
    ("notice_length", NoticeLength(4096)),
    ("long_failed_suffix", TerminalLength(100)),
    ("usage_oversized", OversizedUsage("1.8446744073709552e+19")),
];

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.as_object().unwrap().get(key).unwrap()
}

fn string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn size(spec: &Json, key: &str) -> usize {
    usize::try_from(field(spec, key).as_int().unwrap().to_i64().unwrap()).unwrap()
}

fn expand(spec: &Json) -> Vec<Vec<u8>> {
    if let Some(line) = spec.as_str() {
        return vec![line.as_bytes().to_vec()];
    }
    let text = |key| string(field(spec, key));
    match text("rule") {
        "hex" => {
            let hex = text("bytes");
            assert_eq!(hex.len() % 2, 0);
            vec![
                (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect(),
            ]
        }
        "nest" => {
            let depth = size(spec, "depth");
            vec![
                format!(
                    "{}{}0{}{}",
                    text("prefix"),
                    "[".repeat(depth),
                    "]".repeat(depth),
                    text("suffix")
                )
                .into_bytes(),
            ]
        }
        "repeat_in_line" => vec![
            format!(
                "{}{}{}",
                text("prefix"),
                text("text").repeat(size(spec, "count")),
                text("suffix")
            )
            .into_bytes(),
        ],
        "numbered_notices" => (0..size(spec, "count"))
            .map(|i| {
                format!(r#"{{"type":"item.completed","item":{{"type":"error","message":"{i}"}}}}"#)
                    .into_bytes()
            })
            .collect(),
        rule => panic!("unknown line rule {rule}"),
    }
}

const COMPLETED: &[u8] = br#"{"type":"turn.completed"}"#;

fn replay(case: &Json, append_completion: bool) -> (StreamAccumulator, bool) {
    let mut decoder = CodexStreamDecoder::default();
    let mut acc = StreamAccumulator::default();
    let mut drain_failed = false;
    'stdout: for spec in field(case, "lines").as_array().unwrap() {
        for bytes in expand(spec) {
            match decoder.line(&bytes) {
                Ok(records) => {
                    decoder.commit();
                    for record in records {
                        acc.apply(record);
                    }
                }
                Err(LineFault::Malformed) => {
                    decoder.rollback();
                    drain_failed = true;
                    break 'stdout;
                }
            }
        }
    }
    if append_completion && !drain_failed {
        for record in decoder.line(COMPLETED).unwrap() {
            acc.apply(record);
        }
        decoder.commit();
    }
    for line in field(case, "stderr").as_array().unwrap() {
        if let Some(diagnostic) = decoder.stderr_line(string(line)) {
            acc.apply(StreamRecord::Diagnostic(diagnostic));
        }
    }
    (acc, drain_failed)
}

fn object<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Object(JsonObject::from_entries(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

fn usage(acc: &StreamAccumulator) -> Json {
    let Some(usage) = &acc.usage else {
        return Json::Null;
    };
    let mut values = JsonObject::new();
    for (key, count) in &usage.tokens {
        assert!(
            TOKEN_FIELDS.contains(&key.as_str()),
            "unexpected token key {key}"
        );
        assert!(!values.contains_key(key), "duplicate usage key {key}");
        values.insert(key, Json::Str(count.to_string()));
    }
    for (key, value) in &usage.other {
        assert!(
            !TOKEN_FIELDS.contains(&key.as_str()) || value.0.parse::<u64>().is_err(),
            "token count {key} stored as other"
        );
        assert!(!values.contains_key(key), "duplicate usage key {key}");
        values.insert(key, Json::Str(value.0.clone()));
    }
    Json::Object(values)
}

const TOKEN_FIELDS: &[&str] = &[
    "input_tokens",
    "cached_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
];

fn diagnostic(acc: &StreamAccumulator) -> Json {
    let Some(diagnostic) = &acc.failure_diagnostic else {
        return Json::Null;
    };
    let source = match diagnostic.source {
        DiagnosticSource::Stream(source) => source,
        DiagnosticSource::Stderr => "stderr",
    };
    let mut value = object([
        ("category", Json::text(diagnostic.category)),
        ("reason", Json::text(diagnostic.reason)),
        ("source", Json::text(source)),
    ]);
    if let Some(reset) = &diagnostic.reset_at {
        let reset = match reset {
            ResetAt::Number(text) => parse(&text.0).unwrap(),
            ResetAt::Text(text) => Json::text(text),
        };
        value.as_object_mut().unwrap().insert("reset_at", reset);
    }
    value
}

fn facts(acc: &StreamAccumulator) -> Json {
    object([
        (
            "session_id",
            acc.session_id.clone().map_or(Json::Null, Json::Str),
        ),
        ("summary", acc.summary.clone().map_or(Json::Null, Json::Str)),
        ("saw_final_message", Json::Bool(acc.saw_final_message)),
        ("num_turns", acc.num_turns.map_or(Json::Null, integer)),
        ("is_error", acc.is_error.map_or(Json::Null, Json::Bool)),
        (
            "terminal",
            acc.terminal
                .as_ref()
                .map_or(Json::Null, |t| Json::text(&t.subtype)),
        ),
        ("notices", Json::texts(&acc.notices)),
        ("unparsable_lines", integer(acc.unparsable_lines)),
        ("usage", usage(acc)),
        ("diagnostic", diagnostic(acc)),
    ])
}

fn integer(value: u64) -> Json {
    parse(&value.to_string()).unwrap()
}

fn patch(difference: Difference, expected: &mut Json, statuses: &mut Vec<Json>) -> bool {
    let fields = expected.as_object_mut().unwrap();
    match difference {
        FaultBeforeMessage | FaultAfterAnswer => {
            let mut prefix = StreamAccumulator::default();
            if matches!(difference, FaultAfterAnswer) {
                prefix.summary = Some("answer".into());
                prefix.saw_final_message = true;
            }
            *expected = facts(&prefix);
            *statuses = vec![Json::text("failed"); EXITS.len()];
            return true;
        }
        SessionFallsThrough => {
            fields.insert("session_id", Json::text("later"));
        }
        NoticeCount(count) => fields
            .get_mut("notices")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .truncate(count),
        NoticeLength(count) => {
            let notices = fields.get_mut("notices").unwrap().as_array_mut().unwrap();
            notices[0] = Json::Str(string(&notices[0]).chars().take(count).collect());
        }
        TerminalLength(count) => {
            let terminal = fields.get_mut("terminal").unwrap();
            *terminal = Json::Str(string(terminal).chars().take(count).collect());
        }
        OversizedUsage(text) => {
            let usage = fields.get_mut("usage").unwrap().as_object_mut().unwrap();
            usage.insert("input_tokens", Json::text(text));
        }
    }
    false
}

fn compare_fields(id: &str, actual: &Json, expected: &Json) {
    let actual = actual.as_object().unwrap();
    let expected = expected.as_object().unwrap();
    assert_eq!(actual.len(), expected.len(), "{id}: field count");
    for (key, want) in expected.iter() {
        let got = actual.get(key).unwrap();
        if want.as_object().is_some() {
            compare_fields(id, got, want);
        } else {
            assert_eq!(got, want, "{id}: {key}");
        }
    }
}

fn python_facts(case: &Json) -> Json {
    let mut python = field(case, "facts").clone();
    let summary = python.as_object_mut().unwrap().get_mut("summary").unwrap();
    // The lone surrogate has no Rust string representation. Preserve its Python text
    // for the stale-entry check, while comparing ordinary summaries as decoded strings.
    if let Ok(decoded) = parse(string(summary)) {
        *summary = decoded;
    }
    python
}

fn check_case(case: &Json, listed: Option<Difference>, changes: &mut RuleChanges) {
    let id = string(field(case, "id"));
    let (acc, drain_failed) = replay(case, false);
    let cancelled = field(case, "cancelled").as_bool().unwrap();
    let statuses: Vec<Json> = EXITS
        .iter()
        .map(|&exit| {
            Json::text(
                settle_status(&CodexStreamPolicy, &acc, exit, cancelled, drain_failed).as_str(),
            )
        })
        .collect();
    let mut expected_statuses = field(case, "statuses").as_array().unwrap().clone();
    if !field(case, "drain_exception").is_null() {
        assert!(listed.is_none(), "{id}: Python drain failure is listed");
        assert!(drain_failed, "{id}: stdout drain fault");
        assert_eq!(statuses, expected_statuses, "{id}: status");
        compare_fields(id, &facts(&acc), &python_facts(case));
        return;
    }

    let python = python_facts(case);
    let mut expected = python.clone();
    let expected_fault =
        listed.is_some_and(|diff| patch(diff, &mut expected, &mut expected_statuses));
    if listed.is_some() {
        assert!(
            python != expected || field(case, "statuses").as_array().unwrap() != &expected_statuses,
            "{id}: stale difference"
        );
    }

    if !expected_fault
        && apply_completion_rule(case, &mut expected, &mut expected_statuses, changes)
    {
        let (completed, fault) = replay(case, true);
        assert!(!fault, "{id}: appended completion drain fault");
        assert_eq!(
            settle_status(&CodexStreamPolicy, &completed, EXITS[0], cancelled, fault).as_str(),
            "completed",
            "{id}: appended completion"
        );
    }

    assert_eq!(drain_failed, expected_fault, "{id}: stdout drain fault");
    assert_eq!(statuses, expected_statuses, "{id}: status");
    compare_fields(id, &facts(&acc), &expected);
    for exit in EXITS {
        assert_eq!(
            CodexStreamPolicy.continuation_reason(&acc, exit),
            None,
            "{id}"
        );
    }
}

#[test]
fn codex_exec_stream_matches_python_oracle() {
    let corpus = parse(CASES).unwrap();
    let mut seen = BTreeSet::new();
    let mut matched = BTreeSet::new();
    let mut changes = RuleChanges::default();
    for case in corpus.as_array().unwrap() {
        let id = string(field(case, "id"));
        assert!(seen.insert(id), "duplicate case {id}");
        let listed = DIFFERENCES
            .iter()
            .find(|&&(name, _)| name == id)
            .map(|&(_, diff)| diff);
        if listed.is_some() {
            matched.insert(id);
        }
        check_case(case, listed, &mut changes);
    }
    assert_eq!(changes.provisional, 37);
    assert_eq!(changes.completion_required, 27);
    assert_eq!(
        matched.len(),
        DIFFERENCES.len(),
        "unused or duplicate difference"
    );
}
