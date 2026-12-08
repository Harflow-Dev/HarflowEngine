//! Shared by the big-integer history tests: a scripted event page over raw stored bodies, and
//! the expected text of one rendered event written the way Python's `json.dumps` writes it.
#![allow(dead_code)]
use crate::ctl_reads_support::*;
use hf_domain::ctl::{caller::PidObservation, identity::PRODUCT_VERSION};
use hf_interfaces::ctl::dispatch::dispatch;

/// 10**30, which `serde_json` reads as a float.
pub const BIG: &str = "1000000000000000000000000000000";

pub fn settled() -> Fake {
    fake("completed", Some(0), PidObservation::Absent)
}

/// Pages that serve the first `limit` of the stored bodies, as the real store does.
pub fn script(fake: &mut Fake, bodies: Vec<Vec<u8>>) {
    fake.history.pages = Box::new(move |query| {
        let mut page = page_of(&query.task);
        let mut start = 0;
        for (seq, body) in bodies.iter().take(query.limit).enumerate() {
            let mut row = event_row(start, seq as u64, "notice", "");
            row.body = body.clone();
            row.end = start + body.len() as u64 + 1;
            start = row.end;
            page.events.push(row);
        }
        page.decoded = page.events.len();
        page.has_newer = bodies.len() > query.limit;
        page.span = Some((0, page.decoded as u64 - 1));
        Ok(page)
    });
}

/// A stored body with stale envelope fields and `extra` members, as raw JSON text.
pub fn body(extra: &str) -> Vec<u8> {
    let comma = if extra.is_empty() { "" } else { "," };
    format!(r#"{{"seq":99,"kind":"other","v":7{comma}{extra}}}"#).into_bytes()
}

pub fn events_out(bodies: Vec<Vec<u8>>) -> (i32, String) {
    let mut fake = settled();
    script(&mut fake, bodies);
    let out = dispatch(&args(&["task-events", ID, "--json"]), &fake);
    (out.code, out.stdout)
}

/// The printed text of the `events` array of a successful document.
pub fn events_of(bodies: Vec<Vec<u8>>) -> String {
    let (code, stdout) = events_out(bodies);
    assert_eq!(code, 0, "{stdout}");
    segment(&stdout).to_string()
}

pub fn segment(stdout: &str) -> &str {
    let start = stdout.find(r#""events": "#).unwrap() + r#""events": "#.len();
    let end = stdout.find(r#", "gaps": "#).unwrap();
    &stdout[start..end]
}

/// One rendered event: the envelope plus `extra` members (key, JSON text), keys sorted.
pub fn event(seq: u64, extra: &[(&str, &str)]) -> String {
    let version = format!("\"{PRODUCT_VERSION}\"");
    let mut pairs = vec![
        ("format", r#""harflow.event""#.to_string()),
        ("kind", r#""notice""#.to_string()),
        ("observed_at", "null".to_string()),
        ("product", r#""harflow""#.to_string()),
        ("product_version", version),
        ("seq", seq.to_string()),
        ("v", "1".to_string()),
    ];
    pairs.extend(extra.iter().map(|(key, text)| (*key, text.to_string())));
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    let members: Vec<String> = pairs
        .iter()
        .map(|(key, text)| format!("\"{key}\": {text}"))
        .collect();
    format!("{{{}}}", members.join(", "))
}

/// `[a, b, ...]` as Python prints a list.
pub fn list(items: &[&str]) -> String {
    format!("[{}]", items.join(", "))
}

pub fn repeated(text: &str, count: usize) -> Vec<&str> {
    vec![text; count]
}
