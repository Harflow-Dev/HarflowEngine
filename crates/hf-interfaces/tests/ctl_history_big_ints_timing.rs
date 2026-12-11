#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task-events` and `status --brief` over large bodies that hold a misread integer: a very
//! long object key, and a path 127 levels deep with many siblings. Time must grow linearly with
//! the body. Every such event is over the size limit, so it prints as a stub whose `bytes` is the
//! Python-exact size of the cut event: that size contains the integer's digits, not its float
//! spelling.
mod ctl_big_ints_support;
mod ctl_reads_support;
use ctl_big_ints_support::*;
use ctl_reads_support::*;
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::Value;
use std::time::Instant;

const READ_WINDOW: usize = 1 << 20;

/// What a body over the size limit prints as, given the size of the event it would have been.
fn stub(size: usize) -> String {
    event(
        0,
        &[
            ("bytes", &size.to_string()),
            ("oversized", "true"),
            ("truncated", "true"),
        ],
    )
}

/// Runs `render` and returns the seconds it took with what it returned.
fn timed<T>(render: impl FnOnce() -> T) -> (f64, T) {
    let start = Instant::now();
    let found = render();
    (start.elapsed().as_secs_f64(), found)
}

/// Checks the two sizes of one scenario: each renders the expected text, quickly, and doubling
/// the input does not more than triple the time.
fn linear(scenario: impl Fn(usize) -> (Vec<u8>, String)) {
    let (small, double) = (scenario(1), scenario(2));
    for (raw, _) in [&small, &double] {
        assert!(raw.len() < READ_WINDOW, "{} bytes", raw.len());
    }
    let (first, text) = timed(|| events_of(vec![small.0.clone()]));
    assert_eq!(text, list(&[&small.1]));
    assert!(first < 20.0, "{first}s");
    let (second, text) = timed(|| events_of(vec![double.0.clone()]));
    assert_eq!(text, list(&[&double.1]));
    assert!(second < 3.0 * first + 1.0, "{first}s then {second}s");
    assert!(second < 20.0, "{second}s");
    eprintln!("timing: {first:.3}s then {second:.3}s");
}

/// `n` one-digit numbers, `n % 10` each.
fn digits(n: usize) -> String {
    (0..n)
        .map(|i| (i % 10).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// The first 48 of those, as the 50-item cut of `[BIG, 1.5, ...]` prints them.
fn cut_list() -> String {
    let rest: Vec<String> = (0..48).map(|i| (i % 10).to_string()).collect();
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    format!("[{BIG}, 1.5, {}]", rest.join(", "))
}

/// `{"input": {"<key>": [BIG, 1.5, <items>, <tail>]}}` and the stub it prints as.
fn long_key(key_bytes: usize, items: usize, tail: bool) -> (Vec<u8>, String) {
    let key = "k".repeat(key_bytes);
    let end = if tail {
        format!(",{BIG}")
    } else {
        String::new()
    };
    let raw = body(&format!(
        r#""input":{{"{key}":[{BIG},1.5,{}{end}]}}"#,
        digits(items)
    ));
    let input = format!(r#"{{"{key}": {}}}"#, cut_list());
    let size = event(0, &[("input", &input), ("truncated", "true")]).len();
    (raw, stub(size))
}

#[test]
fn a_long_key_with_the_integer_beneath_it_renders_in_linear_time() {
    linear(|scale| long_key(300_000 * scale, 7_500 * scale, true));
}

#[test]
fn a_long_key_over_many_small_items_renders_in_linear_time() {
    linear(|scale| long_key(300_000 * scale, 50_000 * scale, true));
}

#[test]
fn the_digits_of_an_integer_under_a_long_key_are_counted_in_the_size() {
    let (raw, expected) = long_key(20_000, 60, false);
    assert_eq!(events_of(vec![raw.clone()]), list(&[&expected]));
    // The same body with the float spelling of the integer is 26 bytes shorter.
    let floats = String::from_utf8(raw).unwrap().replace(BIG, "1e30");
    let size = |text: &str| {
        text.split(r#""bytes": "#)
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .parse::<usize>()
            .unwrap()
    };
    let kept = events_of(vec![floats.into_bytes()]);
    assert_eq!(size(&expected) - size(&kept), 26);
}

/// The members `k00000: n % 10`, `count` of them, as raw text with a trailing comma.
fn siblings(count: usize) -> String {
    (0..count)
        .map(|n| format!(r#""k{n:05}":{},"#, n % 10))
        .collect()
}

/// The same members as the event prints them, with a trailing comma.
fn printed(count: usize) -> String {
    (0..count)
        .map(|n| format!(r#""k{n:05}": {}, "#, n % 10))
        .collect()
}

/// A body nested to the depth `serde_json` accepts (127 containers) with `count` siblings at
/// several levels and the integer at the bottom, and the stub it prints as. The event keeps four
/// levels: the siblings deeper down are cut with everything else there.
fn deep(count: usize) -> (Vec<u8>, String) {
    let rich = [0, 1, 2, 3, 40, 100];
    let level = |depth: usize| {
        if rich.contains(&depth) {
            siblings(count)
        } else {
            String::new()
        }
    };
    let mut chain = format!(r#"{{"b":{BIG}}}"#);
    for depth in (1..126).rev() {
        chain = format!(r#"{{{}"n":{chain}}}"#, level(depth));
    }
    let raw = body(&format!(r#"{}"n":{chain}"#, level(0)));
    let mut shown = r#"{"n": "..."}"#.to_string();
    for _ in 1..4 {
        shown = format!(r#"{{{}"n": {shown}}}"#, printed(count));
    }
    let top: Vec<(String, String)> = (0..count)
        .map(|n| (format!("k{n:05}"), (n % 10).to_string()))
        .collect();
    let mut pairs: Vec<(&str, &str)> = top.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    pairs.push(("n", &shown));
    pairs.push(("truncated", "true"));
    (raw, stub(event(0, &pairs).len()))
}

#[test]
fn a_path_127_levels_deep_with_many_siblings_renders_in_linear_time() {
    linear(|scale| deep(6_000 * scale));
}

#[test]
fn the_integer_at_the_bottom_of_127_levels_is_found_and_dropped_with_its_cut() {
    let (raw, expected) = deep(1_000);
    assert_eq!(events_of(vec![raw]), list(&[&expected]));
}

/// A recent `tool_call` line whose body carries a long key beside the integer.
fn brief(raw: &str) -> Vec<String> {
    let mut fake = settled();
    fake.history.recent = vec![raw.as_bytes().to_vec()];
    let out = dispatch(&args(&["status", ID, "--brief", "--json"]), &fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let doc: Value = serde_json::from_str(&out.stdout).unwrap();
    let lines = doc["task"]["recent_activity"].as_array().unwrap();
    lines
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_brief_status_over_a_long_key_prints_the_exact_integer_in_linear_time() {
    let scenario = |scale: usize| {
        let key = "k".repeat(300_000 * scale);
        let items = digits(7_500 * scale);
        format!(
            r#"{{"kind":"tool_call","tool":"t","input":{{"{key}":[1.5,{items}]}},"command":{BIG}}}"#
        )
    };
    let (first, lines) = timed(|| brief(&scenario(1)));
    assert_eq!(lines, [format!("tool  t  {BIG}")]);
    let (second, lines) = timed(|| brief(&scenario(2)));
    assert_eq!(lines, [format!("tool  t  {BIG}")]);
    assert!(first < 20.0 && second < 20.0, "{first}s then {second}s");
    assert!(second < 3.0 * first + 1.0, "{first}s then {second}s");
    eprintln!("timing brief: {first:.3}s then {second:.3}s");
}
