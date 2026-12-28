#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod stream_oracle_support;

use hf_backends::vibe::VibeStreamPolicy;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_interfaces::{
    vibe_ndjson::VibeParser,
    workflow::json_text::{Limits, parse, parse_with},
};
use std::collections::BTreeMap;
use stream_oracle_support::{EXITS, compare, field, replay};

const CORPUS: &str = include_str!("fixtures/vibe_stream_oracle/cases.json");
const RECORDED: &str = include_str!("fixtures/vibe_stream_oracle/recorded.json");

#[derive(Clone, Copy)]
enum Difference {
    BrokenLine(usize),
    FirstSession,
    TurnMarker,
    NoticeLength,
    WarningAction,
    DenialCount,
    OversizeDenialId,
    NoticeCount,
    NoticeCountWithWarning,
    DistinctEffectIds,
    ToolText,
    InputConflict(&'static str, bool),
    StderrTurnLimit,
}

const DIFFERENCES: &[(&str, Difference)] = &[
    ("stderr_turn_limit", Difference::StderrTurnLimit),
    ("fault_after_limit", Difference::BrokenLine(2)),
    ("line_cut_off", Difference::BrokenLine(2)),
    ("line_cut_off_early", Difference::BrokenLine(1)),
    ("line_nan", Difference::BrokenLine(2)),
    ("line_surrogate", Difference::BrokenLine(1)),
    ("line_deep", Difference::BrokenLine(2)),
    ("bound_session_long", Difference::FirstSession),
    ("bound_session_control", Difference::FirstSession),
    ("bound_turn_long", Difference::TurnMarker),
    ("bound_turn_control", Difference::TurnMarker),
    ("bound_denial_id_long", Difference::OversizeDenialId),
    ("bound_notice", Difference::NoticeLength),
    ("bound_warning", Difference::WarningAction),
    ("bound_denials_70", Difference::DenialCount),
    ("bound_denials_65_pair", Difference::DenialCount),
    ("bound_notices_101", Difference::NoticeCount),
    (
        "bound_warning_when_full",
        Difference::NoticeCountWithWarning,
    ),
    (
        "bound_warning_when_full_then_second",
        Difference::NoticeCountWithWarning,
    ),
    ("effect_id_numbers", Difference::DistinctEffectIds),
    ("detail_tool_object", Difference::ToolText),
    (
        "input_numbers_equal",
        Difference::InputConflict("1.0", false),
    ),
    (
        "input_number_bool",
        Difference::InputConflict("true", false),
    ),
    (
        "input_numbers_equal_after_answer",
        Difference::InputConflict("1.0", true),
    ),
];

const RECORDED_DIFFERENCES: &[(&str, Difference)] = &[
    ("recorded_cap_exit_3", Difference::StderrTurnLimit),
    ("recorded_resumecap_exit_3", Difference::StderrTurnLimit),
];

// The neutral diagnostic has no HTTP status or provider code. Payment diagnostics
// from stderr use the same source as other stderr diagnostics.
fn normalize_python(python: &mut Json) {
    if let Some(diagnostic) = entry(entry(python, "facts"), "failure_diagnostic").as_object_mut() {
        diagnostic.remove("http_status");
        diagnostic.remove("provider_code");
        if diagnostic.get("source").and_then(Json::as_str) == Some("stderr:vibe_http_error") {
            diagnostic.insert("source", Json::text("stderr"));
        }
    }
}

fn entry<'a>(value: &'a mut Json, key: &str) -> &'a mut Json {
    value.as_object_mut().unwrap().get_mut(key).unwrap()
}

fn facts(value: &mut Json) -> &mut JsonObject {
    entry(value, "facts").as_object_mut().unwrap()
}

fn list<'a>(fields: &'a mut JsonObject, key: &str) -> &'a mut Vec<Json> {
    fields.get_mut(key).unwrap().as_array_mut().unwrap()
}

impl Difference {
    fn fault_at(self) -> Option<usize> {
        match self {
            Self::BrokenLine(index) => Some(index),
            Self::FirstSession => Some(0),
            Self::TurnMarker => Some(2),
            _ => None,
        }
    }

    fn apply(self, expected: &mut Json, refusal_warning: &Json) {
        if let Some(index) = self.fault_at() {
            self.apply_fault(expected, index);
            return;
        }
        match self {
            Self::NoticeLength => {
                let notice = &mut list(facts(expected), "notices")[0];
                *notice = Json::Str(notice.as_str().unwrap().chars().take(4096).collect());
            }
            Self::WarningAction => {
                let notice = &mut list(facts(expected), "notices")[0];
                let text = notice.as_str().unwrap();
                *notice = Json::text(&text.replace(&"é".repeat(5000), &"é".repeat(3800)));
            }
            Self::DenialCount => list(facts(expected), "denials").truncate(64),
            Self::OversizeDenialId => {
                let denials = list(facts(expected), "denials");
                denials.push(denials[0].clone());
            }
            Self::NoticeCount => list(facts(expected), "notices").truncate(100),
            Self::NoticeCountWithWarning => {
                let notices = list(facts(expected), "notices");
                let warning = notices.pop().unwrap();
                notices.truncate(99);
                notices.push(warning);
            }
            Self::DistinctEffectIds => {
                let rows = entry(expected, "rows").as_array_mut().unwrap();
                for (index, id) in [(2, "1.0"), (3, "True")] {
                    let mut row = rows[1].clone();
                    for event in entry(&mut row, "events").as_array_mut().unwrap() {
                        *entry(event, "call_id") = Json::text(id);
                    }
                    rows[index] = row;
                }
            }
            // Python renders a tool that is not text with `repr`, Rust with JSON.
            Self::ToolText => {
                let rows = entry(expected, "rows").as_array_mut().unwrap();
                let events = entry(&mut rows[1], "events").as_array_mut().unwrap();
                *entry(&mut events[0], "tool") = Json::text(r#"{"a": 1}"#);
            }
            Self::InputConflict(number, after_answer) => {
                let fields = facts(expected);
                let denials = list(fields, "denials");
                let mut second = denials[0].as_object().unwrap().clone();
                second.remove("error_code");
                second.remove("refusal_text");
                second.insert(
                    "tool_input",
                    parse(&format!(r#"{{"n":{number}}}"#)).unwrap(),
                );
                second.insert("denial_category", Json::text("unclassified"));
                second.insert(
                    "denial_remedy",
                    Json::text("Inspect the refusal text. No remedy is inferred."),
                );
                second.insert(
                    "classification_basis",
                    parse(r#"{"reason":"insufficient_evidence"}"#).unwrap(),
                );
                denials.push(Json::Object(second));
                if after_answer {
                    fields.insert("summary", Json::Null);
                    fields.insert("saw_final_message", Json::Bool(false));
                    list(fields, "notices").push(refusal_warning.clone());
                }
            }
            Self::StderrTurnLimit => {
                *entry(entry(expected, "continuation"), "3") = Json::text("turn_cap");
            }
            Self::BrokenLine(_) | Self::FirstSession | Self::TurnMarker => unreachable!(),
        }
    }

    fn apply_fault(self, expected: &mut Json, index: usize) {
        entry(expected, "rows").as_array_mut().unwrap()[index..].fill(Json::Null);
        let fields = facts(expected);
        fields.insert("is_error", Json::Bool(true));
        fields.insert("unparsable_lines", Json::int(0));
        match self {
            Self::FirstSession => {
                fields.insert("session_id", Json::Null);
                list(fields, "denials").clear();
                list(fields, "notices").clear();
            }
            Self::TurnMarker => {
                fields.insert("summary", Json::text("one"));
                fields.insert("saw_final_message", Json::Bool(true));
            }
            Self::BrokenLine(1) => {
                fields.insert("summary", Json::Null);
                fields.insert("saw_final_message", Json::Bool(false));
            }
            _ => {}
        }
        for (key, _) in EXITS {
            *entry(entry(expected, "status"), key) = Json::text("failed");
            *entry(entry(expected, "continuation"), key) = Json::Null;
        }
    }
}

#[test]
fn vibe_stream_matches_python_with_listed_differences() {
    // Encode Python's unrepresentable oracle scalar as a placeholder. The stdout
    // escape is nested and must reach the drain literally.
    let corpus = CORPUS.replace(r#""\ud800""#, r#""<lone surrogate>""#);
    let cases = parse_with(
        &corpus,
        Limits {
            max_bytes: 2 << 20,
            max_depth: 128,
        },
    )
    .unwrap();
    let cases = cases.as_array().unwrap();
    let conflict = cases
        .iter()
        .find(|case| field(case, "id").as_str() == Some("input_numbers_equal"))
        .unwrap();
    let warning = &field(field(field(conflict, "python"), "facts"), "notices")
        .as_array()
        .unwrap()[0];
    let mut differences = BTreeMap::from_iter(DIFFERENCES.iter().copied());
    assert_eq!(differences.len(), DIFFERENCES.len(), "duplicate difference");
    let mut failures = Vec::new();
    for case in cases {
        let id = field(case, "id").as_str().unwrap();
        let (actual, fault) = replay::<VibeParser>(case, &VibeStreamPolicy);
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
                difference.map(|difference| {
                    move |expected: &mut Json| difference.apply(expected, warning)
                }),
            )
            .into_iter()
            .map(|failure| format!("{id}: {failure}")),
        );
    }
    assert!(
        differences.is_empty(),
        "unused differences: {:?}",
        differences.keys()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Runs recorded from vibe 3.2.4; each case id ends with the exit code the CLI gave.
#[test]
fn recorded_runs_match_python_with_listed_differences() {
    let cases = parse(RECORDED).unwrap();
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 10);
    let mut differences = BTreeMap::from_iter(RECORDED_DIFFERENCES.iter().copied());
    assert_eq!(
        differences.len(),
        RECORDED_DIFFERENCES.len(),
        "duplicate difference"
    );
    for case in cases {
        let id = field(case, "id").as_str().unwrap();
        let (actual, fault) = replay::<VibeParser>(case, &VibeStreamPolicy);
        assert!(fault.is_none(), "{id}");
        let (_, exit) = id.rsplit_once('_').unwrap();
        let expected = if exit == "0" { "completed" } else { "failed" };
        assert_eq!(
            field(field(&actual, "status"), exit).as_str(),
            Some(expected),
            "{id}"
        );
        let mut python = field(case, "python").clone();
        normalize_python(&mut python);
        let difference = differences.remove(id);
        let failures = compare(
            python,
            actual,
            difference.map(|difference| {
                move |expected: &mut Json| difference.apply(expected, &Json::Null)
            }),
        );
        assert!(failures.is_empty(), "{id}: {}", failures.join("\n"));
    }
    assert!(
        differences.is_empty(),
        "unused differences: {:?}",
        differences.keys()
    );
}
