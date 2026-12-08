#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The text of the brief status fields that are stored as something other than a string:
//! `str(value)` for `outcome` and `failure_diagnostic` (cut to 160 bytes), and
//! `json.dumps(value, ensure_ascii=False)` for `summary`, `error` and `note` (cut to 1 KiB).
//! Expectations are what Python writes for the same stored value.
mod ctl_reads_support;
use ctl_reads_support::*;
use hf_domain::ctl::caller::PidObservation;
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::Value;

/// The brief task of a stored status that also holds `"<field>": <raw_json>`.
fn brief_of(field: &str, raw_json: &str) -> Value {
    let mut fake = fake("completed", Some(0), PidObservation::Absent);
    let extra: &'static str = Box::leak(format!(",\"{field}\":{raw_json}").into_boxed_str());
    fake.status_extra = extra;
    let out = dispatch(&args(&["status", ID, "--json", "--brief"]), &fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str::<Value>(&out.stdout).unwrap()["task"].clone()
}

fn text_of(field: &str, raw_json: &str) -> String {
    let task = brief_of(field, raw_json);
    task[field]
        .as_str()
        .unwrap_or_else(|| panic!("{task}"))
        .to_owned()
}

#[test]
fn a_non_object_outcome_is_written_as_python_str() {
    let cases: [(&str, &str); 13] = [
        ("[1, 2]", "[1, 2]"),
        ("[1, [2, [3]]]", "[1, [2, [3]]]"),
        ("[true, false, null]", "[True, False, None]"),
        ("true", "True"),
        ("false", "False"),
        ("[1e16, 0.1, 1.5]", "[1e+16, 0.1, 1.5]"),
        ("1e16", "1e+16"),
        ("0.1", "0.1"),
        ("7", "7"),
        ("-3", "-3"),
        ("[]", "[]"),
        (r#"["it's", "é\"x"]"#, "[\"it's\", 'é\"x']"),
        (r#"[{"k": [1, null]}]"#, "[{'k': [1, None]}]"),
    ];
    for (stored, expected) in cases {
        assert_eq!(text_of("outcome", stored), expected, "outcome {stored}");
        assert_eq!(
            text_of("failure_diagnostic", stored),
            expected,
            "diagnostic {stored}"
        );
    }
}

#[test]
fn a_list_holding_a_single_key_dictionary_uses_the_python_repr_of_it() {
    assert_eq!(
        text_of("outcome", r#"[{"k": "it's"}]"#),
        "[{'k': \"it's\"}]"
    );
    assert_eq!(
        text_of("failure_diagnostic", r#"[{"k": {"j": 1}}]"#),
        "[{'k': {'j': 1}}]"
    );
}

#[test]
fn a_string_outcome_stays_raw() {
    assert_eq!(text_of("outcome", r#""it's \"raw\" é""#), "it's \"raw\" é");
    assert_eq!(text_of("failure_diagnostic", r#""plain""#), "plain");
}

#[test]
fn a_long_list_outcome_is_cut_to_160_bytes_and_reported() {
    let items = vec!["1"; 200].join(",");
    let task = brief_of("outcome", &format!("[{items}]"));
    let shown = task["outcome"].as_str().unwrap();
    assert_eq!(shown.len(), 160);
    assert!(shown.starts_with("[1, 1, 1, "), "{shown}");
    assert!(
        task["truncated_fields"]
            .as_array()
            .unwrap()
            .contains(&"outcome".into())
    );
}

#[test]
fn a_non_string_summary_and_error_are_written_as_json_dumps() {
    let cases: [(&str, &str); 10] = [
        ("[1,2]", "[1, 2]"),
        ("[[1,[2]],{\"a\":1}]", "[[1, [2]], {\"a\": 1}]"),
        ("[true,false,null]", "[true, false, null]"),
        ("true", "true"),
        ("false", "false"),
        ("null", "null"),
        ("[1e16,0.1]", "[1e+16, 0.1]"),
        ("5", "5"),
        (r#"{"k":"é"}"#, "{\"k\": \"é\"}"),
        (
            r#"["it's","a\"b\n\u0001"]"#,
            "[\"it's\", \"a\\\"b\\n\\u0001\"]",
        ),
    ];
    for (stored, expected) in cases {
        for field in ["summary", "error"] {
            let task = brief_of(field, stored);
            if stored == "null" {
                // The reference skips a null, so the field is absent.
                assert!(task.get(field).is_none(), "{field}");
                continue;
            }
            assert_eq!(task[field].as_str().unwrap(), expected, "{field} {stored}");
        }
    }
}

#[test]
fn strings_in_summary_and_error_are_unchanged() {
    for field in ["summary", "error"] {
        assert_eq!(
            text_of(field, r#""it's \"é\" [1]""#),
            "it's \"é\" [1]",
            "{field}"
        );
    }
}

#[test]
fn a_long_non_string_summary_is_cut_to_1_kib_and_reported() {
    let items = vec!["1"; 2000].join(",");
    let task = brief_of("summary", &format!("[{items}]"));
    let shown = task["summary"].as_str().unwrap();
    assert_eq!(shown.len(), 1024);
    assert!(shown.starts_with("[1, 1, 1, "), "{shown}");
    assert!(
        task["truncated_fields"]
            .as_array()
            .unwrap()
            .contains(&"summary".into())
    );
}

#[test]
fn a_short_non_string_summary_is_not_reported_as_cut() {
    let task = brief_of("summary", "[1,2]");
    assert!(
        !task["truncated_fields"]
            .as_array()
            .unwrap()
            .contains(&"summary".into())
    );
}

// `note` is rebuilt by the status document from its typed source, not read from the stored
// blob, so a stored non-string `note` is not observable here.
// The `sessions.orchestrator` of a header is bounded by `bound_header`, which `status --brief`
// does not reach; `task-list-page` does, and ctl_brief_python_text_cuts.rs covers it there.
