#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Admission of a caller environment: ordering, the shared bounds, the typed refusal and
//! the generic refusal that non-UTF-8 text and key-shape failures keep.
use crate::task_runtime::{
    Error,
    dispatch_failure::{self, Stage, failure},
    dispatch_policy::environment_from,
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::environment::{
    MAX_ENVIRONMENT_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_ENVIRONMENT_KEY_BYTES,
    MAX_ENVIRONMENT_RECORD_BYTES,
};
use hf_interfaces::task_runtime::{decode_environment, encode_environment};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::Path};

type Input = Vec<(OsString, OsString)>;

fn os(text: &str) -> OsString {
    OsString::from(text)
}
fn entry(key: &str, value: usize) -> (OsString, OsString) {
    (os(key), os(&"v".repeat(value)))
}
fn numbered(count: usize) -> Input {
    (0..count)
        .map(|i| (os(&format!("K{i:05}")), os("x")))
        .collect()
}
fn admitted(values: Input) -> Result<(), Error> {
    environment_from(values).map(|_| ())
}
fn assert_bounds(values: Input) {
    let result = admitted(values);
    assert!(
        matches!(result, Err(Error::EnvironmentBounds)),
        "{result:?}"
    );
}
fn assert_generic(values: Input) {
    let result = admitted(values);
    assert!(matches!(result, Err(Error::Refused)), "{result:?}");
}
fn six(value: usize) -> Input {
    ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|k| entry(k, value))
        .collect()
}

#[test]
fn an_environment_is_sorted_and_encoded_canonically() {
    let (sorted, encoded) = environment_from(vec![
        (os("ZED"), os("1")),
        (os("ALPHA"), os("")),
        (os("MID"), os("a\nb")),
    ])
    .unwrap();
    let keys: Vec<_> = sorted.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["ALPHA", "MID", "ZED"]);
    assert_eq!(encoded, encode_environment(&sorted).unwrap());
    assert_eq!(decode_environment(&encoded).unwrap(), sorted);
    assert!(environment_from(Vec::new()).unwrap().0.is_empty());
}

#[test]
fn count_boundary() {
    assert!(admitted(numbered(MAX_ENVIRONMENT_ENTRIES)).is_ok());
    assert_bounds(numbered(MAX_ENVIRONMENT_ENTRIES + 1));
    assert!(admitted(numbered(300)).is_ok());
}

#[test]
fn record_and_key_boundaries() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 3;
    assert!(admitted(vec![entry("K", at)]).is_ok());
    assert_bounds(vec![entry("K", at + 1)]);
    let key = "K".repeat(MAX_ENVIRONMENT_KEY_BYTES);
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 2 - MAX_ENVIRONMENT_KEY_BYTES;
    assert!(admitted(vec![entry(&key, at)]).is_ok());
    assert_bounds(vec![entry(&key, at + 1)]);
    assert_bounds(vec![entry(&format!("{key}K"), 0)]);
}

#[test]
fn total_boundary() {
    let value = MAX_ENVIRONMENT_BYTES / 6 - 11;
    assert!(admitted(six(value)).is_ok());
    assert_bounds(six(value + 1));
    let mut extra = six(value);
    extra.push(entry("G", 0));
    assert_bounds(extra);
}

#[test]
fn multibyte_text_is_measured_in_bytes() {
    let mut text = "\u{e9}".repeat(65_534);
    text.push('a');
    assert_eq!(text.len(), MAX_ENVIRONMENT_RECORD_BYTES - 3);
    assert!(admitted(vec![(os("K"), os(&text))]).is_ok());
    text.push('a');
    assert_bounds(vec![(os("K"), os(&text))]);
    let key = "\u{1F980}".repeat(MAX_ENVIRONMENT_KEY_BYTES / 4);
    assert!(admitted(vec![(os(&key), os("x"))]).is_ok());
    assert_bounds(vec![(os(&format!("{key}\u{e9}")), os("x"))]);
}

#[test]
fn non_utf8_and_key_shape_failures_are_the_generic_refusal() {
    assert_generic(vec![(os("K"), OsString::from_vec(vec![0xff, 0xfe]))]);
    assert_generic(vec![(OsString::from_vec(vec![b'K', 0xc3]), os("v"))]);
    assert_generic(vec![(os(""), os("v"))]);
    assert_generic(vec![(os("A=B"), os("v"))]);
    assert_generic(vec![(os("DUP"), os("1")), (os("DUP"), os("2"))]);
    assert_generic(vec![(os("K"), os("a\0b"))]);
}

#[test]
fn generic_causes_win_over_an_oversize_environment() {
    let mut values = numbered(MAX_ENVIRONMENT_ENTRIES + 1);
    values.push((os("K"), OsString::from_vec(vec![0xff])));
    assert_generic(values);
    let mut values = numbered(MAX_ENVIRONMENT_ENTRIES + 1);
    values.push((os("A=B"), os("v")));
    assert_generic(values);
    let mut values = six(MAX_ENVIRONMENT_BYTES / 6);
    values.push((os(""), os("v")));
    assert_generic(values);
}

#[test]
fn the_bound_refusal_is_typed_clear_and_state_free() {
    for mapped in [
        dispatch_failure::admission(&Error::EnvironmentBounds),
        failure(
            Path::new("/state/root"),
            &Error::EnvironmentBounds,
            Stage::Open,
        ),
    ] {
        let RunFailure::Refused(text) = mapped else {
            panic!("expected a refusal: {mapped:?}");
        };
        assert!(text.contains("4096 variables"), "{text}");
        assert!(text.contains("128 KiB per variable"), "{text}");
        assert!(text.contains("768 KiB in total"), "{text}");
        assert!(text.ends_with("No state was changed."), "{text}");
        assert!(!text.contains("/state/root"), "{text}");
    }
}

#[test]
fn other_admission_errors_keep_the_generic_refusal() {
    for error in [
        Error::Refused,
        Error::Poisoned,
        Error::NotStarted("x".into()),
    ] {
        let RunFailure::Refused(text) = dispatch_failure::admission(&error) else {
            panic!("expected a refusal");
        };
        assert_eq!(text, "Standalone launch admission refused or incomplete.");
    }
}
