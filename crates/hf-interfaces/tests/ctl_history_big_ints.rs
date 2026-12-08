#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task-events` over stored bodies holding integers that `serde_json` misreads as floats
//! (above `u64::MAX`, below `i64::MIN`, and `-0`): they print as Python prints them, and every
//! other value keeps its spelling. Expected text is written by hand.
mod ctl_big_ints_support;
mod ctl_reads_support;
use ctl_big_ints_support::*;
use ctl_reads_support::*;
use hf_domain::ctl::caller::PidObservation;
use hf_interfaces::ctl::dispatch::dispatch;

const U64_MAX: &str = "18446744073709551615";
const U64_OVER: &str = "18446744073709551616";
const I64_MIN: &str = "-9223372036854775808";
const I64_UNDER: &str = "-9223372036854775809";
const NEG_BIG: &str = "-1000000000000000000000000000000";

fn one(extra: &str) -> String {
    events_of(vec![body(extra)])
}

#[test]
fn a_nested_big_integer_prints_its_digits() {
    let text = format!(r#""input":{{"big":{BIG}}}"#);
    let expected = list(&[&event(0, &[("input", &format!(r#"{{"big": {BIG}}}"#))])]);
    assert_eq!(one(&text), expected);
}

#[test]
fn the_64_bit_limits_are_unchanged_and_one_beyond_them_is_exact() {
    let extra = format!(r#""a":{U64_MAX},"b":{U64_OVER},"c":{I64_MIN},"d":{I64_UNDER}"#);
    let expected = list(&[&event(
        0,
        &[
            ("a", U64_MAX),
            ("b", U64_OVER),
            ("c", I64_MIN),
            ("d", I64_UNDER),
        ],
    )]);
    assert_eq!(one(&extra), expected);
}

#[test]
fn a_negative_thirty_one_digit_integer_keeps_its_sign_and_digits() {
    let expected = list(&[&event(0, &[("n", NEG_BIG)])]);
    assert_eq!(one(&format!(r#""n":{NEG_BIG}"#)), expected);
}

#[test]
fn bodies_without_a_misread_integer_print_byte_for_byte_as_before() {
    let items: Vec<String> = (0..50).map(|n| n.to_string()).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let extra = format!(
        concat!(
            r#""a":1.5,"b":1e16,"c":0.1,"d":-0.0,"e":1e-7,"u":"café","#,
            r#""truncated":false,"oversized":2.5,"l":[{}]"#
        ),
        refs.join(",")
    );
    let expected = list(&[&event(
        0,
        &[
            ("a", "1.5"),
            ("b", "1e+16"),
            ("c", "0.1"),
            ("d", "-0.0"),
            ("e", "1e-07"),
            ("u", &format!("\"caf{}u00e9\"", '\\')),
            ("truncated", "false"),
            ("oversized", "2.5"),
            ("l", &list(&refs)),
        ],
    )]);
    assert_eq!(one(&extra), expected);
}

#[test]
fn a_float_beside_a_big_integer_keeps_its_spelling() {
    let extra = format!(r#""cost":0.25,"big":{BIG},"n":1e16"#);
    let expected = list(&[&event(0, &[("big", BIG), ("cost", "0.25"), ("n", "1e+16")])]);
    assert_eq!(one(&extra), expected);
}

#[test]
fn negative_zero_integers_print_as_zero_and_negative_zero_floats_do_not() {
    let extra = r#""z":-0,"f":-0.0,"l":[-0,0,-0.0],"o":{"k":-0}"#;
    let expected = list(&[&event(
        0,
        &[
            ("f", "-0.0"),
            ("l", "[0, 0, -0.0]"),
            ("o", r#"{"k": 0}"#),
            ("z", "0"),
        ],
    )]);
    assert_eq!(one(extra), expected);
}

#[test]
fn a_list_of_sixty_big_integers_is_cut_to_fifty_and_flagged() {
    let items = vec![BIG; 60].join(",");
    let expected = list(&[&event(
        0,
        &[("l", &list(&repeated(BIG, 50))), ("truncated", "true")],
    )]);
    assert_eq!(one(&format!(r#""l":[{items}]"#)), expected);
}

#[test]
fn depth_cuts_keep_digits_at_the_limit_and_leak_none_beyond_it() {
    let kept = format!(r#""s":{{"b":{{"c":{{"d":{BIG}}}}}}}"#);
    let expected = list(&[&event(
        0,
        &[("s", &format!(r#"{{"b": {{"c": {{"d": {BIG}}}}}}}"#))],
    )]);
    assert_eq!(one(&kept), expected);
    let cut = format!(r#""s":{{"b":{{"c":{{"d":{{"e":{BIG}}}}}}}}}"#);
    let expected = list(&[&event(
        0,
        &[
            ("s", r#"{"b": {"c": {"d": {"e": "..."}}}}"#),
            ("truncated", "true"),
        ],
    )]);
    assert_eq!(one(&cut), expected);
}

#[test]
fn a_long_string_is_cut_beside_a_big_integer_that_stays_exact() {
    let extra = format!(r#""s":"{}","big":{BIG}"#, "x".repeat(2001));
    let cut = format!("\"{}...\"", "x".repeat(2000));
    let expected = list(&[&event(
        0,
        &[("big", BIG), ("s", &cut), ("truncated", "true")],
    )]);
    assert_eq!(one(&extra), expected);
}

#[test]
fn a_body_key_named_truncated_holding_a_big_integer_leaks_no_digits_when_a_cut_overwrites_it() {
    let uncut = list(&[&event(0, &[("truncated", BIG)])]);
    assert_eq!(one(&format!(r#""truncated":{BIG}"#)), uncut);
    let extra = format!(r#""truncated":{BIG},"s":"{}""#, "x".repeat(2001));
    let cut = format!("\"{}...\"", "x".repeat(2000));
    let text = one(&extra);
    assert_eq!(
        text,
        list(&[&event(0, &[("s", &cut), ("truncated", "true")])])
    );
    assert!(!text.contains("1000000"));
}

#[test]
fn envelope_members_holding_big_integers_never_reach_the_event() {
    let extra = format!(
        r#""seq":{BIG},"v":{BIG},"observed_at":{BIG},"raw_offset":{BIG},"source_ts":-0,"task_id":{NEG_BIG},"x":1.5"#
    );
    let raw = format!(r#"{{"kind":"other",{extra}}}"#).into_bytes();
    assert_eq!(events_of(vec![raw]), list(&[&event(0, &[("x", "1.5")])]));
}

#[test]
fn an_event_is_a_stub_over_sixteen_kibibytes_of_python_exact_size_and_not_at_exactly_that() {
    let list_text = vec![BIG; 30].join(",");
    let pad = |fill: usize| {
        let fields: String = (0..7)
            .map(|n| format!(r#","f{n}":"{}""#, "a".repeat(1900)))
            .collect();
        format!(r#""l":[{list_text}]{fields},"g":"{}""#, "a".repeat(fill))
    };
    let rendered = |fill: usize| {
        let mut extra: Vec<(String, String)> = vec![("l".into(), list(&repeated(BIG, 30)))];
        extra.extend((0..7).map(|n| (format!("f{n}"), format!("\"{}\"", "a".repeat(1900)))));
        extra.push(("g".into(), format!("\"{}\"", "a".repeat(fill))));
        let pairs: Vec<(&str, &str)> = extra
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        event(0, &pairs)
    };
    let base = rendered(0).len();
    let fill = 16_384 - base;
    assert!(fill <= 2000, "{fill}");
    let at_bound = rendered(fill);
    assert_eq!(at_bound.len(), 16_384);
    assert_eq!(events_of(vec![body(&pad(fill))]), list(&[&at_bound]));
    let over = rendered(fill + 1);
    assert_eq!(over.len(), 16_385);
    let stub = event(
        0,
        &[
            ("bytes", "16385"),
            ("oversized", "true"),
            ("truncated", "true"),
        ],
    );
    assert_eq!(events_of(vec![body(&pad(fill + 1))]), list(&[&stub]));
    // The float spelling of the same body is 780 bytes shorter and would not be a stub.
    let floats = pad(fill + 1).replace(BIG, "1e30");
    let kept = events_of(vec![body(&floats)]);
    assert!(!kept.contains("oversized"), "{}", &kept[..200]);
}

#[test]
fn a_page_is_trimmed_by_the_exact_size_of_its_documents() {
    let strings: String = (0..6)
        .map(|n| format!(r#","s{n}":"{}""#, "a".repeat(1900)))
        .collect();
    let make = |big: &str| {
        let items = vec![big; 40].join(",");
        body(&format!(r#""l":[{items}]{strings}"#))
    };
    let count = 21;
    let mut fake = settled();
    script(&mut fake, vec![make("1e30"); count]);
    let out = hf_interfaces::ctl::dispatch::dispatch(
        &ctl_reads_support::args(&["task-events", ctl_reads_support::ID, "--json"]),
        &fake,
    );
    let all: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(all["result"]["events"].as_array().unwrap().len(), count);
    assert_eq!(all["result"]["has_newer"], false);
    script(&mut fake, vec![make(BIG); count]);
    let out = hf_interfaces::ctl::dispatch::dispatch(
        &ctl_reads_support::args(&["task-events", ctl_reads_support::ID, "--json"]),
        &fake,
    );
    let doc: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let kept = doc["result"]["events"].as_array().unwrap().len();
    assert!(kept < count && kept >= 1, "{kept}");
    assert_eq!(doc["result"]["has_newer"], true);
    assert!(out.stdout.contains(BIG));
}

#[test]
fn task_events_refuses_a_run_without_json_so_no_pretty_writer_sees_its_integers() {
    let mut fake = settled();
    script(&mut fake, vec![body(&format!(r#""x":{BIG}"#))]);
    let out = dispatch(&args(&["task-events", ID]), &fake);
    assert_eq!(out.code, 2);
    assert_eq!(out.stdout, "");
    assert_eq!(
        out.stderr,
        "harflow-ctl: error: task-events requires --json\n"
    );
}

#[test]
fn the_pretty_writer_prints_a_result_relative_big_integer_as_the_json_writer_does() {
    // The only reachable pretty path with out-of-band integers: the retention days of
    // `statistics-page`, at `/retention/days` of the bare result and `/result/retention/days`
    // of the envelope.
    let mut fake = fake("running", None, PidObservation::Absent);
    fake.retention = Some(BIG.to_string());
    let window = [
        "--since",
        "2026-01-01T00:00:00Z",
        "--before",
        "2027-01-01T00:00:00Z",
    ];
    let run = |json: bool| {
        let mut list = vec!["statistics-page"];
        list.extend(window);
        list.extend(json.then_some("--json"));
        dispatch(&args(&list), &fake)
    };
    let (pretty, compact) = (run(false), run(true));
    assert_eq!((pretty.code, compact.code), (0, 0), "{}", pretty.stderr);
    let days = format!("\"days\": {BIG}");
    assert!(
        compact.stdout.contains(&format!("{days},")),
        "{}",
        compact.stdout
    );
    assert!(
        pretty.stdout.contains(&format!("{days},\n")),
        "{}",
        pretty.stdout
    );
    assert!(pretty.stdout.starts_with("{\n  \""), "{}", pretty.stdout);
    assert!(!pretty.stdout.contains("e+30"), "{}", pretty.stdout);
}
