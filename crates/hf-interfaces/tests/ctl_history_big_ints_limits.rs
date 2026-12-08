#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task-events` bodies at the edges of the big-integer handling: what `serde_json` still
//! rejects (the whole read stays inconsistent), keys that could alias a pointer, duplicate
//! keys, and the cost of a very large body.
mod ctl_big_ints_support;
mod ctl_reads_support;
use ctl_big_ints_support::*;
use serde_json::Value;
use std::time::Instant;

fn inconsistent(raw: Vec<u8>) {
    let (code, stdout) = events_out(vec![raw]);
    assert_eq!(code, 1, "{stdout}");
    let doc: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(doc["error"]["code"], "state_incompatible");
}

#[test]
fn integers_beyond_the_float_range_stay_inconsistent_as_before() {
    // serde rejects an integer above f64::MAX (about 1.8e308), so 309 digits depends on the lead.
    let cases = [(309, "2"), (400, "1"), (4300, "1"), (4301, "1")];
    for (digits, lead) in cases {
        let big = format!("{lead}{}", "0".repeat(digits - 1));
        inconsistent(body(&format!(r#""x":{big}"#)));
    }
    // Up to f64::MAX serde reads the token as a float, and it prints exactly.
    for big in [
        format!("1{}", "0".repeat(307)),
        format!("1{}", "0".repeat(308)),
    ] {
        let expected = list(&[&event(0, &[("x", &big)])]);
        assert_eq!(events_of(vec![body(&format!(r#""x":{big}"#))]), expected);
    }
}

#[test]
fn what_serde_rejects_stays_inconsistent_with_a_big_integer_present() {
    let with = |extra: &str| body(&format!(r#""big":{BIG},{extra}"#));
    inconsistent(with(r#""n":NaN"#));
    inconsistent(with(r#""n":1E400"#));
    inconsistent(with(r#""n":"\ud800""#));
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend(body(&format!(r#""big":{BIG}"#)));
    inconsistent(bom);
    let text = String::from_utf8(body(&format!(r#""big":{BIG}"#))).unwrap();
    inconsistent(text.encode_utf16().flat_map(u16::to_le_bytes).collect());
}

#[test]
fn nesting_of_127_levels_is_read_and_128_is_inconsistent() {
    let nested = |levels: usize| {
        let open = "[".repeat(levels - 1);
        let close = "]".repeat(levels - 1);
        format!(r#"{{"x":{open}{BIG}{close}}}"#).into_bytes()
    };
    let (code, stdout) = events_out(vec![nested(127)]);
    assert_eq!(code, 0, "{stdout}");
    assert!(!stdout.contains("1000000"), "digits beyond the depth cut");
    assert!(stdout.contains(r#""..."#));
    inconsistent(nested(128));
}

#[test]
fn keys_that_alias_json_pointers_do_not_move_the_digits() {
    let slash = format!(r#""a/b":{BIG},"a":{{"b":5.5}}"#);
    let expected = list(&[&event(0, &[("a", r#"{"b": 5.5}"#), ("a/b", BIG)])]);
    assert_eq!(events_of(vec![body(&slash)]), expected);
    let tilde = format!(r#""~1":{BIG},"/":7.5,"~0":-0"#);
    let expected = list(&[&event(0, &[("/", "7.5"), ("~0", "0"), ("~1", BIG)])]);
    assert_eq!(events_of(vec![body(&tilde)]), expected);
}

#[test]
fn the_serde_private_number_key_stays_an_object() {
    let extra = format!(r#""$serde_json::private::Number":"123","x":{BIG}"#);
    let expected = list(&[&event(
        0,
        &[("$serde_json::private::Number", r#""123""#), ("x", BIG)],
    )]);
    assert_eq!(events_of(vec![body(&extra)]), expected);
}

#[test]
fn a_duplicate_key_keeps_its_last_value_in_either_order() {
    let cases = [
        (format!(r#""x":{BIG},"x":1"#), "x", "1".to_string()),
        (format!(r#""x":1,"x":{BIG}"#), "x", BIG.to_string()),
        (r#""x":-0,"x":2.5"#.to_string(), "x", "2.5".to_string()),
        (
            format!(r#""o":{{"x":{BIG}}},"o":{{"y":2.5}}"#),
            "o",
            r#"{"y": 2.5}"#.to_string(),
        ),
        (
            format!(r#""o":{{"y":2.5}},"o":{{"x":{BIG}}}"#),
            "o",
            format!(r#"{{"x": {BIG}}}"#),
        ),
        (
            format!(r#""o":{{"x":{BIG}}},"o":{{"x":2.5}}"#),
            "o",
            r#"{"x": 2.5}"#.to_string(),
        ),
        (
            format!(r#""o":{{"x":2.5}},"o":{{"x":{BIG}}}"#),
            "o",
            format!(r#"{{"x": {BIG}}}"#),
        ),
    ];
    for (extra, key, value) in cases {
        let expected = list(&[&event(0, &[(key, &value)])]);
        let text = events_of(vec![body(&extra)]);
        assert_eq!(text, expected, "{extra}");
        assert_eq!(text.contains("1000000"), value.contains(BIG), "{extra}");
    }
}

/// A body of `keys` small members, one big integer and one float, and the stub it renders to.
fn wide(keys: usize) -> (Vec<u8>, String) {
    let mut members: Vec<(String, String)> = (0..keys)
        .map(|n| (format!("k{n:06}"), (n % 10).to_string()))
        .collect();
    members.push(("big".into(), BIG.into()));
    members.push(("f".into(), "1.5".into()));
    let text: Vec<String> = members
        .iter()
        .map(|(k, v)| format!("\"{k}\":{v}"))
        .collect();
    let pairs: Vec<(&str, &str)> = members
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let size = event(0, &pairs).len();
    (
        body(&text.join(",")),
        event(
            0,
            &[
                ("bytes", &size.to_string()),
                ("oversized", "true"),
                ("truncated", "true"),
            ],
        ),
    )
}

#[test]
fn a_megabyte_body_renders_in_time_that_grows_linearly() {
    let timed = |keys: usize| {
        let (raw, expected) = wide(keys);
        let start = Instant::now();
        let text = events_of(vec![raw]);
        (start.elapsed().as_secs_f64(), text, expected)
    };
    let (small, text, expected) = timed(80_000);
    assert_eq!(text, list(&[&expected]));
    assert!(small < 20.0, "{small}s");
    let (double, text, expected) = timed(160_000);
    assert_eq!(text, list(&[&expected]));
    assert!(double < 3.0 * small + 1.0, "{small}s then {double}s");
}
