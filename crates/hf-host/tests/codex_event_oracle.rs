#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::StreamDecoder;
use hf_domain::{
    stream_observation::StreamAccumulator,
    workflow::json::{Json, JsonObject},
};
use hf_interfaces::{
    codex_config::configured_writable_roots, codex_ndjson::CodexStreamDecoder,
    workflow::json_text::parse,
};
use std::collections::BTreeMap;

const EVENTS: &str = include_str!("fixtures/codex_event_oracle/events.json");
const ROOTS: &str = include_str!("fixtures/codex_event_oracle/roots.json");

const DIFFERENCES: &[(&str, &str)] = &[
    (
        "id_number_float",
        r#"[[{"call_id":"1","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"}],[{"call_id":"1.0","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"},{"call_id":"1.0","exit_code":0,"kind":"tool_result","ok":true,"output_tail":"out"}]]"#,
    ),
    (
        "id_number_true",
        r#"[[{"call_id":"1","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"}],[{"call_id":"True","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"},{"call_id":"True","exit_code":0,"kind":"tool_result","ok":true,"output_tail":"out"}]]"#,
    ),
    ("id_list_completed_first", "[null,null]"),
    ("id_object_completed_first", "[null,null]"),
    (
        "file_id_list",
        r#"[[{"call_id":"[\"a\", 1]:/a","category":"edit","input_preview":"{\"kind\": \"update\", \"path\": \"/a\"}","kind":"tool_call","path":"/a","tool":"file_change"}],[{"call_id":"[\"a\", 1]:/a","kind":"tool_result","ok":true,"output_tail":""}]]"#,
    ),
    (
        "file_id_object",
        r#"[[{"call_id":"{\"a\": \"b\"}:/a","category":"edit","input_preview":"{\"kind\": \"update\", \"path\": \"/a\"}","kind":"tool_call","path":"/a","tool":"file_change"}],[{"call_id":"{\"a\": \"b\"}:/a","kind":"tool_result","ok":true,"output_tail":""}]]"#,
    ),
    (
        "exit_negative_zero",
        r#"[[{"call_id":"c1","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"}],[{"call_id":"c1","kind":"tool_result","ok":false,"output_tail":""}]]"#,
    ),
    (
        "exit_above_u64",
        r#"[[{"call_id":"c1","category":"shell","command":"ls","input_preview":"ls","kind":"tool_call","tool":"shell"}],[{"call_id":"c1","kind":"tool_result","ok":false,"output_tail":""}]]"#,
    ),
    ("byte_order_mark", r#"["/base"]"#),
    ("crlf_in_text", r#"["/a\r\nb"]"#),
    ("toml_1_1_inline_newline", r#"["/a"]"#),
    ("toml_1_1_escape", r#"["/a"]"#),
];

fn field<'a>(case: &'a Json, key: &str) -> &'a Json {
    case.as_object().unwrap().get(key).unwrap()
}

fn canonical(value: Json) -> Json {
    match value {
        Json::Array(items) => Json::Array(items.into_iter().map(canonical).collect()),
        Json::Object(fields) => {
            let sorted: BTreeMap<_, _> = fields
                .iter()
                .map(|(key, value)| (key.to_owned(), canonical(value.clone())))
                .collect();
            Json::Object(JsonObject::from_entries(sorted.into_iter().collect()))
        }
        scalar => scalar,
    }
}

fn replay(case: &Json) -> Json {
    let mut decoder = CodexStreamDecoder::default();
    let mut acc = StreamAccumulator::default();
    let lines = field(case, "lines").as_array().unwrap();
    Json::Array(
        lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let decoded = decoder
                    .decode(line.as_str().unwrap().as_bytes())
                    .unwrap_or_else(|fault| {
                        panic!("{:?} line {}: {fault:?}", field(case, "id"), index + 1)
                    });
                for record in decoded.stream.iter().cloned() {
                    acc.apply(record);
                }
                let projected = decoder.project(&decoded, &acc);
                decoder.commit();
                if projected.events.is_empty() && projected.omitted > 0 {
                    Json::Null
                } else {
                    Json::Array(
                        projected
                            .events
                            .iter()
                            .map(|event| parse(&event.to_string()).unwrap())
                            .collect(),
                    )
                }
            })
            .collect(),
    )
}

#[test]
fn codex_events_and_roots_match_python_with_listed_differences() {
    let mut differences: BTreeMap<_, _> = DIFFERENCES.iter().copied().collect();
    assert_eq!(differences.len(), DIFFERENCES.len(), "duplicate difference");
    let mut failures = Vec::new();
    for (corpus, expected_key) in [(EVENTS, "events"), (ROOTS, "roots")] {
        for case in parse(corpus).unwrap().as_array().unwrap() {
            let id = field(case, "id").as_str().unwrap();
            let python = canonical(field(case, expected_key).clone());
            let actual = canonical(if expected_key == "events" {
                replay(case)
            } else {
                Json::texts(&configured_writable_roots(
                    field(case, "text").as_str().unwrap(),
                ))
            });
            let expected = if let Some(replacement) = differences.remove(id) {
                if actual == python {
                    failures.push(format!("{id}: stale difference"));
                }
                canonical(parse(replacement).unwrap())
            } else {
                python
            };
            if actual != expected {
                failures.push(format!("{id}: expected {expected:?}, got {actual:?}"));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "unused differences: {differences:?}"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
