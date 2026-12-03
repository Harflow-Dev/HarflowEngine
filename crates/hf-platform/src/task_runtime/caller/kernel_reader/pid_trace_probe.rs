//! Opt-in local probe for independently comparing one kernel process record.
//! The ignored test is never part of the normal test suite's execution.

use super::read_record;
use std::io::{self, Read, Write};
use sysctl::{Ctl, Sysctl};

const PREFIX: &str = "D16-KERNEL ";
const UNKNOWN: &str = "\nD16-KERNEL {\"unknown\":\"unavailable\"}\n";

fn boot_uuid() -> io::Result<String> {
    Ctl::new("kern.bootsessionuuid")
        .and_then(|ctl| ctl.value_string())
        .map(|value| value.to_ascii_lowercase())
        .map_err(|_| io::Error::other("boot identity unavailable"))
}

fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn parse_pid(input: &[u8]) -> Option<u32> {
    let digits = input.strip_suffix(b"\n").unwrap_or(input);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = std::str::from_utf8(digits).ok()?.parse::<u32>().ok()?;
    (value > 0 && i32::try_from(value).is_ok()).then_some(value)
}

fn probe_line() -> String {
    let mut input = Vec::with_capacity(33);
    if io::stdin().take(33).read_to_end(&mut input).is_err() || input.len() > 32 {
        return UNKNOWN.to_owned();
    }
    let Some(pid) = parse_pid(&input) else {
        return UNKNOWN.to_owned();
    };
    let Ok(before) = boot_uuid() else {
        return UNKNOWN.to_owned();
    };
    if !valid_uuid(&before) {
        return UNKNOWN.to_owned();
    }
    let Ok(record) = read_record(pid) else {
        return UNKNOWN.to_owned();
    };
    let Ok(after) = boot_uuid() else {
        return UNKNOWN.to_owned();
    };
    if before != after || !valid_uuid(&after) {
        return UNKNOWN.to_owned();
    }
    format!(
        "\n{PREFIX}{{\"pid\":{},\"parent\":{},\"uid\":{},\"status\":{},\"start_seconds\":{},\"start_microseconds\":{},\"boot\":\"{}\"}}\n",
        record.pid,
        record.parent,
        record.uid,
        record.status,
        record.start_seconds,
        record.start_microseconds,
        after,
    )
}

#[test]
#[ignore = "manual D16 host comparison only; never run in automated suites"]
fn d16_pid_trace_record() {
    let line = probe_line();
    io::stdout()
        .write_all(line.as_bytes())
        .expect("write one probe line");
    io::stdout().flush().expect("flush probe line");
}

#[test]
fn pid_input_is_bounded_positive_ascii_and_signed_pid_range() {
    assert_eq!(parse_pid(b"456\n"), Some(456));
    assert_eq!(parse_pid(b"0"), None);
    assert_eq!(parse_pid(b"+456"), None);
    assert_eq!(parse_pid(b"456\n\n"), None);
    assert_eq!(parse_pid(b"2147483648"), None);
}

#[test]
fn boot_uuid_requires_canonical_lowercase_shape() {
    assert!(valid_uuid("34b11da5-8cfc-4f92-a0c0-ae2720af621a"));
    assert!(!valid_uuid("34B11DA5-8CFC-4F92-A0C0-AE2720AF621A"));
    assert!(!valid_uuid("34b11da5-8cfc-4f92-a0c0-ae2720af621g"));
}
