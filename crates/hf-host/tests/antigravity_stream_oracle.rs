#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod stream_oracle_support;

use hf_backends::antigravity::AntigravityStreamPolicy;
use hf_domain::workflow::json::Json;
use hf_interfaces::{
    antigravity_ndjson::AntigravityParser,
    workflow::json_text::{Limits, parse, parse_with},
};
use std::collections::BTreeMap;
use stream_oracle_support::{EXITS, compare, field, replay};

const CORPUS: &str = include_str!("fixtures/antigravity_stream_oracle/cases.json");
const RECORDED: &str = include_str!("fixtures/antigravity_stream_oracle/recorded.json");

#[derive(Clone, Copy)]
enum Difference {
    Fault(usize),
    Notice,
    NoticeAndBody,
    Denials,
    NoticesAndDenials,
    DenialBody,
    Replace(&'static str, &'static str),
    InvalidCount,
    WideUsage,
    RepeatedDenials(&'static [usize]),
    ResumeTotals([i64; 5]),
}

const DIFFERENCES: &[(&str, Difference)] = &[
    ("denied_two_results", Difference::RepeatedDenials(&[2])),
    (
        "capture_resume",
        Difference::ResumeTotals([12613, 2, 0, 0, 12615]),
    ),
    (
        "capture_live_live_resume",
        Difference::ResumeTotals([12680, 3, 0, 0, 12683]),
    ),
    ("line_cut_off", Difference::Fault(2)),
    ("line_cut_off_after_result", Difference::Fault(2)),
    ("line_nan", Difference::Fault(1)),
    ("line_inf_number", Difference::Fault(1)),
    ("line_surrogate", Difference::Fault(1)),
    ("line_deep", Difference::Fault(1)),
    ("bound_session_long", Difference::Fault(0)),
    ("bound_step_session_long", Difference::Fault(0)),
    ("bound_session_control", Difference::Fault(0)),
    ("bound_step_session_control", Difference::Fault(0)),
    ("bound_notice", Difference::Notice),
    ("bound_denied_notice", Difference::NoticeAndBody),
    ("bound_denials_70", Difference::Denials),
    ("bound_denials_110", Difference::NoticesAndDenials),
    ("bound_denial_body", Difference::DenialBody),
    (
        "denied_without_action",
        Difference::Replace(
            r#"{"display_name": "é", "count": 1.0}"#,
            r#"{"count": 1.0, "display_name": "é"}"#,
        ),
    ),
    (
        "denied_key_order",
        Difference::Replace(r#"{"b": 1, "a": 2}"#, r#"{"a": 2, "b": 1}"#),
    ),
    ("index_list", Difference::Replace("['a', 1]", r#"["a", 1]"#)),
    ("index_dict", Difference::Replace("{'a': 1}", r#"{"a": 1}"#)),
    (
        "tool_name_list",
        Difference::Replace("['a', 1]", r#"["a", 1]"#),
    ),
    (
        "tool_name_inner_list",
        Difference::Replace("['a', 1]", r#"["a", 1]"#),
    ),
    (
        "tool_name_dict",
        Difference::Replace("{'a': 1}", r#"{"a": 1}"#),
    ),
    (
        "tool_name_inner_dict",
        Difference::Replace("{'a': 1}", r#"{"a": 1}"#),
    ),
    ("result_turns_negative", Difference::InvalidCount),
    ("result_turns_huge", Difference::InvalidCount),
    ("result_usage_huge", Difference::WideUsage),
];

fn entry<'a>(value: &'a mut Json, key: &str) -> &'a mut Json {
    value.as_object_mut().unwrap().get_mut(key).unwrap()
}

fn list<'a>(value: &'a mut Json, key: &str) -> &'a mut Vec<Json> {
    entry(value, key).as_array_mut().unwrap()
}

fn events(value: &mut Json) -> impl Iterator<Item = &mut Json> {
    list(value, "rows")
        .iter_mut()
        .filter_map(|row| row.as_object_mut()?.get_mut("events")?.as_array_mut())
        .flatten()
}

fn apply_fault(expected: &mut Json, index: usize) {
    list(expected, "rows")[index..].fill(Json::Null);
    let facts = entry(expected, "facts");
    *entry(facts, "is_error") = Json::Bool(true);
    *entry(facts, "unparsable_lines") = Json::int(0);
    if index <= 1 {
        for key in ["summary", "num_turns", "usage"] {
            *entry(facts, key) = Json::Null;
        }
        *entry(facts, "result_count") = Json::int(0);
        *entry(facts, "saw_final_message") = Json::Bool(false);
    }
    if index == 0 {
        *entry(facts, "session_id") = Json::Null;
    }
    for (exit, _) in EXITS {
        *entry(entry(expected, "status"), exit) = Json::text("failed");
    }
}

fn replace_text(value: &mut Json, from: &str, to: &str) {
    if let Json::Str(text) = value {
        *text = text.replace(from, to);
    }
}

impl Difference {
    fn fault_at(self) -> Option<usize> {
        if let Self::Fault(index) = self {
            Some(index)
        } else {
            None
        }
    }

    fn apply(self, expected: &mut Json) {
        match self {
            Self::Fault(index) => apply_fault(expected, index),
            Self::Notice | Self::NoticeAndBody => {
                let truncate = |notice: &mut Json| {
                    *notice = Json::Str(notice.as_str().unwrap().chars().take(4096).collect());
                };
                list(entry(expected, "facts"), "notices")
                    .iter_mut()
                    .for_each(truncate);
                for event in
                    events(expected).filter(|e| field(e, "kind").as_str() == Some("notice"))
                {
                    truncate(entry(event, "text"));
                }
                if matches!(self, Self::NoticeAndBody) {
                    let body = &mut list(entry(expected, "facts"), "denials")[0];
                    // 1,024 bytes of a two-byte character.
                    *entry(body, "action") = Json::Str("é".repeat(512));
                    body.as_object_mut()
                        .unwrap()
                        .insert("truncated", Json::Bool(true));
                }
            }
            Self::Denials | Self::NoticesAndDenials => {
                let facts = entry(expected, "facts");
                list(facts, "denials").truncate(64);
                if matches!(self, Self::NoticesAndDenials) {
                    list(facts, "notices").truncate(100);
                    let items = list(&mut list(expected, "rows")[1], "events");
                    items.drain(100..110);
                }
            }
            Self::DenialBody => {
                let body = list(entry(expected, "facts"), "denials")[0]
                    .as_object_mut()
                    .unwrap();
                body.remove("detail");
                body.insert("truncated", Json::Bool(true));
            }
            Self::Replace(from, to) => {
                for notice in list(entry(expected, "facts"), "notices") {
                    replace_text(notice, from, to);
                }
                for event in events(expected) {
                    let fields = event.as_object_mut().unwrap();
                    for key in ["tool", "call_id", "message_id", "text"] {
                        if let Some(value) = fields.get_mut(key) {
                            replace_text(value, from, to);
                        }
                    }
                }
            }
            Self::RepeatedDenials(rows) => remove_repeated_denials(expected, rows),
            Self::ResumeTotals(local) => resume_totals(expected, local),
            Self::InvalidCount | Self::WideUsage => apply_number(self, expected),
        }
    }
}

fn apply_number(difference: Difference, expected: &mut Json) {
    let facts = entry(expected, "facts");
    match difference {
        Difference::InvalidCount => *entry(facts, "num_turns") = Json::Null,
        Difference::WideUsage => {
            *entry(entry(facts, "usage"), "input_tokens") =
                parse("1.1805916207174113e+21").unwrap();
        }
        _ => unreachable!(),
    }
    for event in events(expected).filter(|e| field(e, "kind").as_str() == Some("usage")) {
        match difference {
            Difference::InvalidCount => *entry(event, "num_turns") = Json::Null,
            // The event reads the stored number again, which can move its last digit.
            Difference::WideUsage => {
                *entry(entry(event, "usage"), "input_tokens") =
                    parse("1.1805916207174112e+21").unwrap();
            }
            _ => unreachable!(),
        }
    }
}

fn remove_repeated_denials(expected: &mut Json, rows: &[usize]) {
    let facts = entry(expected, "facts");
    for key in ["notices", "denials"] {
        let items = list(facts, key);
        assert_eq!(items.len(), rows.len() + 1);
        assert!(items.iter().all(|item| item == &items[0]));
        items.truncate(1);
    }
    let first = list(entry(expected, "facts"), "notices")[0].clone();
    for &row in rows {
        let items = list(&mut list(expected, "rows")[row], "events");
        let count = items.len();
        items.retain(|event| {
            field(event, "kind").as_str() != Some("notice") || field(event, "text") != &first
        });
        assert_eq!(items.len() + 1, count);
    }
}

fn count(value: &Json) -> i64 {
    value.as_int().unwrap().to_i64().unwrap()
}

fn resume_totals(expected: &mut Json, local: [i64; 5]) {
    // Each listed resume contains one result and one DONE agent response with usage.
    let facts = entry(expected, "facts");
    let earlier_turns = count(entry(facts, "num_turns")) - 1;
    let keys = [
        "input_tokens",
        "output_tokens",
        "thinking_tokens",
        "cache_read_tokens",
        "total_tokens",
    ];
    let offsets = keys.map(|key| count(entry(entry(facts, "usage"), key)));
    let subtract = |record: &mut Json| {
        let turns = entry(record, "num_turns");
        *turns = Json::int((count(turns) - earlier_turns).max(0));
        for ((key, total), process) in keys.into_iter().zip(offsets).zip(local) {
            let token = entry(entry(record, "usage"), key);
            *token = Json::int((count(token) - (total - process).max(0)).max(0));
        }
    };
    subtract(facts);
    for event in events(expected).filter(|e| field(e, "kind").as_str() == Some("usage")) {
        subtract(event);
    }
}

fn classify_file_step(expected: &mut Json, active: usize, category: &str, ok: bool) {
    let rows = list(expected, "rows");
    let call = &mut list(&mut rows[active], "events")[0];
    assert_eq!(field(call, "kind").as_str(), Some("tool_call"));
    assert_eq!(
        field(call, "tool").as_str(),
        Some(format!("{category}_file").as_str())
    );
    assert_eq!(field(call, "category").as_str(), Some("other"));
    *entry(call, "category") = Json::text(category);
    let call_id = field(call, "call_id").clone();
    // Python already settles these unfamiliar names on the terminal tool row.
    let settled = &list(&mut rows[active + 1], "events")[0];
    assert_eq!(field(settled, "kind").as_str(), Some("tool_result"));
    assert_eq!(field(settled, "call_id"), &call_id);
    assert_eq!(field(settled, "ok").as_bool(), Some(ok));
    if ok && category != "read" {
        assert_eq!(field(settled, "output_tail").as_str(), Some(""));
    }
}

type RecordedDifference = fn(&mut Json);

const RECORDED_DIFFERENCES: &[(&str, RecordedDifference)] = &[
    ("recorded_edit_exit_0", |expected| {
        classify_file_step(expected, 3, "write", true)
    }),
    ("recorded_denied_two_exit_0", |expected| {
        classify_file_step(expected, 3, "write", false);
        remove_repeated_denials(expected, &[9]);
    }),
    ("recorded_resume_exit_0", |expected| {
        resume_totals(expected, [2136, 70, 67, 26780, 2206])
    }),
    ("recorded_denied_again_exit_0", |expected| {
        classify_file_step(expected, 3, "write", false);
        classify_file_step(expected, 8, "write", false);
        classify_file_step(expected, 13, "edit", false);
        remove_repeated_denials(expected, &[10, 15]);
    }),
    ("recorded_edits_exit_0", |expected| {
        classify_file_step(expected, 3, "read", true);
        classify_file_step(expected, 6, "edit", true);
        classify_file_step(expected, 18, "edit", true);
    }),
];

fn normalize_python(python: &mut Json) {
    if let Some(diagnostic) = entry(entry(python, "facts"), "failure_diagnostic").as_object_mut() {
        diagnostic.remove("http_status");
        diagnostic.remove("provider_code");
    }
}

#[test]
fn antigravity_stream_matches_python_with_listed_differences() {
    // Keep the nested stdout escape intact so the drain receives the original bytes.
    let corpus = CORPUS.replace(r#""\ud800""#, r#""<lone surrogate>""#);
    let cases = parse_with(
        &corpus,
        Limits {
            max_bytes: 8 << 20,
            max_depth: 128,
        },
    )
    .unwrap();
    let cases = cases.as_array().unwrap();
    let mut differences = BTreeMap::from_iter(DIFFERENCES.iter().copied());
    let mut failures = Vec::new();
    if cases.len() != 558 || differences.len() != DIFFERENCES.len() {
        failures.push(format!(
            "case count {} or duplicate difference",
            cases.len()
        ));
    }
    for case in cases {
        let id = field(case, "id").as_str().unwrap();
        let (actual, fault) = replay::<AntigravityParser>(case, &AntigravityStreamPolicy);
        let difference = differences.remove(id);
        let fault_index = fault.map(|(index, _)| index);
        if fault_index != difference.and_then(Difference::fault_at) {
            failures.push(format!("{id}: unexpected fault index {fault_index:?}"));
        }
        let mut python = field(case, "python").clone();
        normalize_python(&mut python);
        failures.extend(
            compare(
                python,
                actual,
                difference.map(|difference| move |expected: &mut Json| difference.apply(expected)),
            )
            .into_iter()
            .map(|failure| format!("{id}: {failure}")),
        );
    }
    if !differences.is_empty() {
        failures.push(format!("unused differences: {:?}", differences.keys()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Runs recorded from agy 1.6.4; the case id ends with the observed exit code.
#[test]
fn recorded_runs_match_python() {
    let cases = parse(RECORDED).unwrap();
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 9);
    let mut differences = BTreeMap::from_iter(RECORDED_DIFFERENCES.iter().copied());
    assert_eq!(differences.len(), RECORDED_DIFFERENCES.len());
    for case in cases {
        let id = field(case, "id").as_str().unwrap();
        let (actual, fault) = replay::<AntigravityParser>(case, &AntigravityStreamPolicy);
        assert!(fault.is_none(), "{id}");
        let (_, exit) = id.rsplit_once('_').unwrap();
        let expected = if exit == "0" { "completed" } else { "failed" };
        assert_eq!(
            field(field(&actual, "status"), exit).as_str(),
            Some(expected),
            "{id}"
        );
        let python = field(case, "python").clone();
        let failures = compare(python, actual, differences.remove(id));
        assert!(failures.is_empty(), "{id}: {}", failures.join("\n"));
    }
    assert!(
        differences.is_empty(),
        "unused differences: {:?}",
        differences.keys()
    );
}
