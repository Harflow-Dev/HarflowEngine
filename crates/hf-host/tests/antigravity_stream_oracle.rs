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
}

const DIFFERENCES: &[(&str, Difference)] = &[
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
    assert_eq!(cases.len(), 7);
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
        let failures = compare(python, actual, None::<fn(&mut Json)>);
        assert!(failures.is_empty(), "{id}: {}", failures.join("\n"));
    }
}
