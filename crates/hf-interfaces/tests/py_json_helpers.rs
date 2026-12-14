#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `py_truthy`, `py_str` and the hand-written rows of `py_number` / `py_dumps`.
use hf_interfaces::py_json::{py_dumps, py_float_repr, py_number, py_str, py_truthy};
use serde_json::{Value, json};

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn truthiness_follows_python() {
    let rows = [
        ("null", false),
        ("false", false),
        ("true", true),
        ("0", false),
        ("0.0", false),
        ("-0.0", false),
        ("1", true),
        ("-1", true),
        ("0.5", true),
        ("1e-300", true),
        ("18446744073709551615", true),
        ("\"\"", false),
        ("\" \"", true),
        ("\"0\"", true),
        ("\"false\"", true),
        ("[]", false),
        ("[0]", true),
        ("[null]", true),
        ("{}", false),
        ("{\"a\": null}", true),
    ];
    for (text, expected) in rows {
        assert_eq!(py_truthy(&parse(text)), expected, "{text}");
    }
}
#[test]
fn str_of_scalars_is_python_str() {
    let rows = [
        (json!("text"), "text"),
        (json!(""), ""),
        (json!(null), "None"),
        (json!(true), "True"),
        (json!(false), "False"),
        (json!(0), "0"),
        (json!(-7), "-7"),
        (json!(u64::MAX), "18446744073709551615"),
        (json!(1.5), "1.5"),
        (json!(1.0), "1.0"),
        (json!(1e16), "1e+16"),
        (json!(1e-5), "1e-05"),
        (json!(-0.0), "-0.0"),
    ];
    for (value, expected) in rows {
        assert_eq!(py_str(&value), expected, "{value}");
    }
}
#[test]
fn str_of_containers_is_json_with_python_separators() {
    assert_eq!(py_str(&json!([1, "a", null])), "[1, \"a\", null]");
    assert_eq!(
        py_str(&json!({"b": 1, "a": [true]})),
        "{\"a\": [true], \"b\": 1}"
    );
    assert_eq!(py_str(&json!([])), "[]");
    assert_eq!(py_str(&json!({})), "{}");
    // Non-ASCII stays literal (ensure_ascii off).
    assert_eq!(py_str(&json!({"k": "é😀"})), "{\"k\": \"é😀\"}");
}
#[test]
fn number_rendering() {
    let n = |v: Value| match v {
        Value::Number(n) => n,
        other => panic!("{other}"),
    };
    assert_eq!(py_number(&n(json!(0))), "0");
    assert_eq!(py_number(&n(json!(i64::MIN))), "-9223372036854775808");
    assert_eq!(py_number(&n(json!(u64::MAX))), "18446744073709551615");
    assert_eq!(py_number(&n(json!(2.0))), "2.0");
    assert_eq!(py_number(&n(json!(0.1))), "0.1");
    assert_eq!(py_number(&n(json!(1e22))), "1e+22");
}
#[test]
fn float_repr_special_values() {
    assert_eq!(py_float_repr(f64::NAN), "nan");
    assert_eq!(py_float_repr(-f64::NAN), "nan");
    assert_eq!(py_float_repr(f64::INFINITY), "inf");
    assert_eq!(py_float_repr(f64::NEG_INFINITY), "-inf");
    assert_eq!(py_float_repr(0.0), "0.0");
    assert_eq!(py_float_repr(-0.0), "-0.0");
}
#[test]
fn float_repr_named_cases() {
    let rows = [
        (1e16, "1e+16"),
        (1e-5, "1e-05"),
        (1e-4, "0.0001"),
        (0.0001, "0.0001"),
        (123_456_789_012_345_680.0, "1.2345678901234568e+17"),
        (5e-324, "5e-324"),
        (1.5, "1.5"),
        (100.0, "100.0"),
        (1e15, "1000000000000000.0"),
        (999_999_999_999_999.9, "999999999999999.9"),
        (1.0e22, "1e+22"),
        (1.7976931348623157e308, "1.7976931348623157e+308"),
        (2.2250738585072014e-308, "2.2250738585072014e-308"),
        (-1e-7, "-1e-07"),
        (-123.456, "-123.456"),
        (0.1 + 0.2, "0.30000000000000004"),
        (1e100, "1e+100"),
        (1.0, "1.0"),
        (1e23, "1e+23"),
        (1.2345e-5, "1.2345e-05"),
    ];
    for (value, expected) in rows {
        assert_eq!(py_float_repr(value), expected, "{value:e}");
    }
}
#[test]
fn dumps_default_separators_and_empty_containers() {
    let v = parse(r#"{"b":[1,2,{"d":{},"c":[]}],"a":null}"#);
    let expected = r#"{"a": null, "b": [1, 2, {"c": [], "d": {}}]}"#;
    assert_eq!(py_dumps(&v, true), expected);
    assert_eq!(py_dumps(&v, false), expected);
    assert_eq!(py_dumps(&json!({}), true), "{}");
    assert_eq!(py_dumps(&json!([]), true), "[]");
    assert_eq!(py_dumps(&json!(null), true), "null");
    assert_eq!(py_dumps(&json!([true, false]), true), "[true, false]");
}
#[test]
fn dumps_escapes_controls_quotes_and_backslashes() {
    let v = json!("\"\\\n\r\t\u{8}\u{c}\u{0}\u{1}\u{1f}/");
    let expected = "\"\\\"\\\\\\n\\r\\t\\b\\f\\u0000\\u0001\\u001f/\"";
    assert_eq!(py_dumps(&v, true), expected);
    assert_eq!(py_dumps(&v, false), expected);
}
#[test]
fn dumps_ascii_mode_escapes_non_ascii_as_utf16_units() {
    assert_eq!(py_dumps(&json!("é"), true), "\"\\u00e9\"");
    assert_eq!(py_dumps(&json!("\u{a0}"), true), "\"\\u00a0\"");
    assert_eq!(py_dumps(&json!("\u{2028}"), true), "\"\\u2028\"");
    assert_eq!(py_dumps(&json!("\u{ffff}"), true), "\"\\uffff\"");
    assert_eq!(py_dumps(&json!("\u{1F600}"), true), "\"\\ud83d\\ude00\"");
    assert_eq!(py_dumps(&json!("\u{10ffff}"), true), "\"\\udbff\\udfff\"");
    assert_eq!(py_dumps(&json!("\u{10000}"), true), "\"\\ud800\\udc00\"");
    // Keys are escaped the same way.
    assert_eq!(py_dumps(&json!({"é": 1}), true), "{\"\\u00e9\": 1}");
}
#[test]
fn dumps_non_ascii_mode_keeps_characters_literal() {
    for c in [
        'é',
        '\u{a0}',
        '\u{85}',
        '\u{2028}',
        '\u{2029}',
        '\u{ffff}',
        '\u{1F600}',
    ] {
        let text = c.to_string();
        assert_eq!(py_dumps(&json!(text), false), format!("\"{c}\""), "{c:?}");
    }
    assert_eq!(py_dumps(&json!({"é": "😀"}), false), "{\"é\": \"😀\"}");
}
#[test]
fn dumps_sorts_keys_by_code_point() {
    let v =
        parse(r#"{"b":1,"B":2,"a":3,"_":4,"é":5,"\uffff":6,"\ud83d\ude00":7,"":8,"aa":9,"a ":10}"#);
    let out = py_dumps(&v, false);
    let keys: Vec<&str> = [
        "\"\":",
        "\"B\":",
        "\"_\":",
        "\"a\":",
        "\"a \":",
        "\"aa\":",
        "\"b\":",
        "\"é\":",
        "\"\u{ffff}\":",
        "\"😀\":",
    ]
    .into();
    let mut last = 0;
    for key in keys {
        let at = out.find(key).unwrap_or_else(|| panic!("{key} in {out}"));
        assert!(at >= last, "{key} out of order in {out}");
        last = at;
    }
    assert!(out.starts_with("{\"\": 8, \"B\": 2, \"_\": 4, \"a\": 3, \"a \": 10, \"aa\": 9"));
}
#[test]
fn dumps_numbers() {
    let v = parse("[0, -1, 1.0, 1e16, 1e-5, 0.5, 12345678901234567, -0.0, 5e-324, 100.0]");
    assert_eq!(
        py_dumps(&v, true),
        "[0, -1, 1.0, 1e+16, 1e-05, 0.5, 12345678901234567, -0.0, 5e-324, 100.0]"
    );
}
#[test]
fn dumps_non_ascii_mode_keeps_delete_literal() {
    assert_eq!(py_dumps(&json!("a\u{7f}b"), false), "\"a\u{7f}b\"");
}
/// CPython's ASCII escaper rewrites everything outside space..`~`, so U+007F becomes `\u007f`.
/// Source bug: `py_dumps(.., true)` leaves DEL literal (`c < 0x20 || !c.is_ascii()` misses it).
#[test]
fn dumps_ascii_mode_escapes_delete_like_cpython() {
    assert_eq!(py_dumps(&json!("a\u{7f}b"), true), "\"a\\u007fb\"");
    assert_eq!(py_dumps(&json!({"\u{7f}": 1}), true), "{\"\\u007f\": 1}");
}
