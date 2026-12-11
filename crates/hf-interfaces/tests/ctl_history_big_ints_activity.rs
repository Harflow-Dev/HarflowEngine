#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The `recent_activity` lines of `status --brief` over stored bodies with integers that
//! `serde_json` misreads: digits print as Python prints them, `-0` is falsy, and bodies serde
//! rejects are skipped as before.
mod ctl_big_ints_support;
mod ctl_reads_support;
use ctl_big_ints_support::*;
use ctl_reads_support::*;
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::Value;

/// The lines of the brief status, through the pretty and the `--json` writers.
fn lines(bodies: &[&str]) -> Vec<String> {
    let mut fake = settled();
    fake.history.recent = bodies.iter().map(|body| body.as_bytes().to_vec()).collect();
    let mut found = Vec::new();
    for flag in [None, Some("--json")] {
        let mut list = vec!["status", ID, "--brief"];
        list.extend(flag);
        let out = dispatch(&args(&list), &fake);
        assert_eq!(out.code, 0, "{}", out.stderr);
        let doc: Value = serde_json::from_str(&out.stdout).unwrap();
        let task = if flag.is_some() { &doc["task"] } else { &doc };
        let lines: Vec<String> = task["recent_activity"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|i| i.as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default();
        found.push(lines);
    }
    assert_eq!(found[0], found[1], "pretty and --json agree");
    found.remove(0)
}

fn call(extra: &str) -> String {
    format!(r#"{{"kind":"tool_call","tool":"t","path":"/p",{extra}}}"#)
}

#[test]
fn a_big_integer_command_prints_its_digits() {
    assert_eq!(
        lines(&[&call(&format!(r#""command":{BIG}"#))]),
        [format!("tool  t  {BIG}")]
    );
    assert_eq!(
        lines(&[&call(&format!(r#""command":-{BIG}"#))]),
        [format!("tool  t  -{BIG}")]
    );
}

#[test]
fn a_negative_zero_command_is_falsy_and_falls_through_to_the_path() {
    assert_eq!(lines(&[&call(r#""command":-0"#)]), ["tool  t  /p"]);
    assert_eq!(lines(&[&call(r#""command":-0.0"#)]), ["tool  t  /p"]);
}

#[test]
fn a_big_integer_beside_floats_keeps_the_float_untouched() {
    let extra = format!(r#""cost":1.5,"command":{BIG}"#);
    assert_eq!(lines(&[&call(&extra)]), [format!("tool  t  {BIG}")]);
}

#[test]
fn a_failed_result_finds_its_call_by_the_exact_call_id() {
    let other = "1000000000000000000000000000001";
    let result = |id: &str| {
        format!(r#"{{"kind":"tool_result","ok":false,"call_id":{id},"output_tail":"boom"}}"#)
    };
    let same = lines(&[
        &call(&format!(r#""tool":"alpha","call_id":{BIG}"#)),
        &result(BIG),
    ]);
    assert_eq!(same[1], "failed  alpha: boom");
    // Both ids read as the same float; only the digits tell them apart.
    let differs = lines(&[
        &call(&format!(r#""tool":"alpha","call_id":{BIG}"#)),
        &result(other),
    ]);
    assert_eq!(differs[1], "failed  a tool call: boom");
}

#[test]
fn bodies_with_integers_serde_cannot_parse_are_skipped_as_before() {
    let notice = |text: &str| format!(r#"{{"kind":"notice","text":"{text}"}}"#);
    for digits in [400, 4301] {
        let huge = format!("1{}", "0".repeat(digits - 1));
        let skipped = format!(r#"{{"kind":"notice","text":"gone","n":{huge}}}"#);
        assert_eq!(
            lines(&[&notice("a"), &skipped, &notice("b")]),
            ["notice  a", "notice  b"],
            "{digits} digits"
        );
    }
}
