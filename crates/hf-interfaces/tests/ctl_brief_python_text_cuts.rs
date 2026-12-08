#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Cuts and `repr` spellings of the Python text of stored non-string values: multibyte
//! characters on the 160-byte (`str()`) and 1 KiB (`json.dumps`) cuts of the brief status,
//! escapes inside `str()` of a list, and the `sessions.orchestrator` of a listed header
//! (`task-list-page`, bounded by `bound_header`, cut by characters; `list` prints the whole
//! merged document and does not bound it).
//! Expectations are what Python writes for the same stored value.
mod ctl_reads_support;
use ctl_reads_support::*;
use hf_domain::ctl::caller::PidObservation;
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::{Value, json};

fn brief_of(field: &str, stored: &Value) -> Value {
    let mut fake = fake("completed", Some(0), PidObservation::Absent);
    let extra: &'static str = Box::leak(format!(",\"{field}\":{stored}").into_boxed_str());
    fake.status_extra = extra;
    let out = dispatch(&args(&["status", ID, "--json", "--brief"]), &fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str::<Value>(&out.stdout).unwrap()["task"].clone()
}

fn cut_fields(task: &Value) -> Vec<String> {
    task["truncated_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
}

/// `["<k letters a><unit>"]` as stored: its Python text starts with `['`, 2 bytes.
fn list_of(letters: usize, unit: &str) -> Value {
    json!([format!("{}{unit}", "a".repeat(letters))])
}

#[test]
fn a_multibyte_character_crossing_the_160_byte_cut_is_dropped_whole() {
    // (unit, letters, kept letters-bytes): the text is `['` + letters + unit + `']`, so the unit
    // starts at byte 2 + letters. Only a character that ends at or below byte 160 is kept.
    let cases: [(&str, usize, &str); 7] = [
        ("\u{e9}", 156, "\u{e9}"),       // bytes 158..160 end on the limit: kept
        ("\u{e9}", 157, ""),             // bytes 159..161 cross it: dropped
        ("\u{e9}", 158, ""),             // starts on the limit: dropped
        ("\u{20ac}", 155, "\u{20ac}"),   // 3 bytes, 157..160: kept
        ("\u{20ac}", 156, ""),           // 158..161 crosses
        ("\u{1f600}", 154, "\u{1f600}"), // 4 bytes, 156..160: kept
        ("\u{1f600}", 156, ""),          // 158..162 crosses
    ];
    for field in ["outcome", "failure_diagnostic"] {
        for (unit, letters, kept) in cases {
            let task = brief_of(field, &list_of(letters, unit));
            let shown = task[field].as_str().unwrap();
            let expected = format!("['{}{kept}", "a".repeat(letters));
            assert_eq!(shown, expected, "{field} {unit:?} after {letters}");
            assert!(shown.len() <= 160 && shown.len() >= 158);
            assert_eq!(cut_fields(&task), [field], "{field}");
        }
    }
}

#[test]
fn a_multibyte_character_crossing_the_1_kib_cut_is_dropped_whole() {
    // The text is `["` + letters + unit + `"]`: the unit starts at byte 2 + letters.
    let cases: [(&str, usize, &str); 6] = [
        ("\u{e9}", 1020, "\u{e9}"),       // 1022..1024: kept
        ("\u{e9}", 1021, ""),             // 1023..1025 crosses
        ("\u{20ac}", 1019, "\u{20ac}"),   // 3 bytes, 1021..1024: kept
        ("\u{20ac}", 1020, ""),           // 1022..1025 crosses
        ("\u{1f600}", 1018, "\u{1f600}"), // 4 bytes, 1020..1024: kept
        ("\u{1f600}", 1021, ""),          // 1023..1027 crosses
    ];
    for field in ["summary", "error"] {
        for (unit, letters, kept) in cases {
            let task = brief_of(field, &list_of(letters, unit));
            let shown = task[field].as_str().unwrap();
            let expected = format!("[\"{}{kept}", "a".repeat(letters));
            assert_eq!(shown, expected, "{field} {unit:?} after {letters}");
            assert!(shown.len() <= 1024 && shown.len() >= 1022);
            // Only the summary is reported as cut by this projection when it is.
            if field == "summary" {
                assert_eq!(cut_fields(&task), ["summary"]);
            }
        }
    }
}

#[test]
fn escapes_inside_a_list_use_the_python_repr_spelling() {
    let cases: [(Value, &str); 8] = [
        (json!(["a\u{1}"]), r"['a\x01']"),
        (json!(["l1\nl2"]), r"['l1\nl2']"),
        (json!(["b\\s"]), r"['b\\s']"),
        (json!(["it's"]), "[\"it's\"]"),
        (json!(["say \"hi\""]), "['say \"hi\"']"),
        (json!(["both ' and \""]), "['both \\' and \"']"),
        (
            json!(["\t\r\u{7f}\u{85}\u{a0}\u{200b}"]),
            r"['\t\r\x7f\x85\xa0\u200b']",
        ),
        (json!([{"k": ["\u{1}"]}]), r"[{'k': ['\x01']}]"),
    ];
    for (stored, expected) in cases {
        for field in ["outcome", "failure_diagnostic"] {
            let task = brief_of(field, &stored);
            assert_eq!(task[field].as_str().unwrap(), expected, "{field} {stored}");
        }
    }
}

fn listed(extra: &str, command: &[&str]) -> Value {
    let mut fake = fake("completed", Some(0), PidObservation::Absent);
    fake.header_extra = Box::leak(extra.to_owned().into_boxed_str());
    let out = dispatch(&args(command), &fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str::<Value>(&out.stdout).unwrap()
}

fn orchestrator_through_page(stored: &Value) -> Vec<Value> {
    let extra = format!(",\"sessions\":{{\"orchestrator\":{stored}}}");
    let page = listed(&extra, &["task-list-page", "--json"]);
    vec![page["result"]["items"][0]["sessions"].clone()]
}

#[test]
fn list_does_not_bound_the_orchestrator() {
    // Pinned as observed: `list` prints the merged document whole.
    let extra = ",\"sessions\":{\"orchestrator\":[\"a\",1],\"other\":2}";
    let list = listed(extra, &["list", "--json"]);
    assert_eq!(
        list["tasks"][0]["sessions"],
        json!({"orchestrator": ["a", 1], "other": 2})
    );
}

#[test]
fn a_list_orchestrator_is_written_as_python_str() {
    for shown in orchestrator_through_page(&json!(["a", 1])) {
        assert_eq!(shown, json!({"orchestrator": "['a', 1]"}));
    }
}

#[test]
fn a_long_orchestrator_is_cut_by_characters_not_bytes() {
    // Character 128 is multibyte, so the cut text is longer than 128 bytes.
    let string = format!("{}\u{e9}tail", "a".repeat(127));
    let expected_string = format!("{}\u{e9}", "a".repeat(127));
    for shown in orchestrator_through_page(&json!(string)) {
        assert_eq!(shown, json!({"orchestrator": expected_string}));
    }
    // `['` is two characters, so 126 letters leave the emoji as the 129th character: dropped,
    // and 125 letters make it the 128th: kept.
    for (letters, keeps_emoji) in [(125, true), (126, false)] {
        let stored = json!([format!("{}\u{1f600}tail", "a".repeat(letters))]);
        let expected = format!(
            "['{}{}",
            "a".repeat(letters),
            if keeps_emoji { "\u{1f600}" } else { "" }
        );
        assert_eq!(expected.chars().count(), 128);
        for shown in orchestrator_through_page(&stored) {
            assert_eq!(shown, json!({"orchestrator": expected}), "{letters}");
        }
    }
}
