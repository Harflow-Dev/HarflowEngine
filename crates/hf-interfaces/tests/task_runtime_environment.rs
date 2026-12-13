#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The HFTE environment codec: bounds, canonical form and hostile input.
use hf_domain::environment::{
    MAX_ENVIRONMENT_BYTES, MAX_ENVIRONMENT_ENCODED_BYTES, MAX_ENVIRONMENT_ENTRIES,
    MAX_ENVIRONMENT_KEY_BYTES, MAX_ENVIRONMENT_RECORD_BYTES,
};
use hf_interfaces::task_runtime::{decode_environment, encode_environment};

const MAGIC: &[u8] = b"HFTE\x01";

type Pairs = Vec<(String, String)>;

fn pair(key: &str, value: String) -> (String, String) {
    (key.to_owned(), value)
}
fn sized(key: usize, value: usize) -> (String, String) {
    ("K".repeat(key), "v".repeat(value))
}
fn numbered(count: usize) -> Pairs {
    (0..count)
        .map(|i| pair(&format!("K{i:05}"), format!("{i}")))
        .collect()
}
fn round_trips(values: &[(String, String)]) {
    let bytes = encode_environment(values).expect("encodes");
    assert!(bytes.len() <= MAX_ENVIRONMENT_ENCODED_BYTES);
    assert_eq!(&decode_environment(&bytes).expect("decodes"), values);
}
fn header(count: u64) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&count.to_be_bytes());
    bytes
}
fn raw(bytes: &mut Vec<u8>, text: &[u8]) {
    bytes.extend_from_slice(&u32::try_from(text.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(text);
}
fn blob(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut bytes = header(entries.len() as u64);
    for (key, value) in entries {
        raw(&mut bytes, key);
        raw(&mut bytes, value);
    }
    bytes
}

#[test]
fn empty_and_ordinary_environments_round_trip() {
    round_trips(&[]);
    round_trips(&[
        pair("PATH", "/usr/bin:/bin".into()),
        pair("EMPTY", String::new()),
    ]);
    assert_eq!(encode_environment(&[]).unwrap(), header(0));
}

#[test]
fn entry_count_boundary() {
    round_trips(&numbered(MAX_ENVIRONMENT_ENTRIES));
    assert!(encode_environment(&numbered(MAX_ENVIRONMENT_ENTRIES + 1)).is_err());
}

#[test]
fn record_boundary_with_a_one_byte_key() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 3;
    assert_eq!(at, 131_069);
    round_trips(&[sized(1, at)]);
    assert!(encode_environment(&[sized(1, at + 1)]).is_err());
}

#[test]
fn record_boundary_with_the_longest_key() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 2 - MAX_ENVIRONMENT_KEY_BYTES;
    round_trips(&[sized(MAX_ENVIRONMENT_KEY_BYTES, at)]);
    assert!(encode_environment(&[sized(MAX_ENVIRONMENT_KEY_BYTES, at + 1)]).is_err());
}

#[test]
fn key_boundary() {
    round_trips(&[sized(MAX_ENVIRONMENT_KEY_BYTES, 0)]);
    assert!(encode_environment(&[sized(MAX_ENVIRONMENT_KEY_BYTES + 1, 0)]).is_err());
}

#[test]
fn total_boundary() {
    let value = MAX_ENVIRONMENT_BYTES / 6 - 10 - 1;
    let keys = ["A", "B", "C", "D", "E", "F"];
    let exact: Pairs = keys.iter().map(|k| pair(k, "v".repeat(value))).collect();
    round_trips(&exact);
    let mut over = exact.clone();
    over[5].1.push('v');
    assert!(encode_environment(&over).is_err());
}

#[test]
fn multibyte_text_counts_bytes_at_the_record_boundary() {
    let mut value = "\u{e9}".repeat(65_534);
    value.push('a');
    assert_eq!(value.len(), 131_069);
    round_trips(&[pair("K", value.clone())]);
    value.push('a');
    assert!(encode_environment(&[pair("K", value)]).is_err());
    let key = "\u{e9}".repeat(MAX_ENVIRONMENT_KEY_BYTES / 2);
    round_trips(&[pair(&key, "x".into())]);
    assert!(encode_environment(&[pair(&format!("{key}a\u{e9}"), "x".into())]).is_err());
}

#[test]
fn awkward_values_round_trip() {
    round_trips(&[
        pair("NL", "line one\nline two\r\n".into()),
        pair("UNICODE", "\u{1F980} caf\u{e9}".into()),
        pair("SPACES", "  padded  ".into()),
        pair("EQUALS", "a=b=c".into()),
    ]);
}

#[test]
fn key_shape_and_nul_are_refused_on_encode() {
    for values in [
        vec![pair("", "v".into())],
        vec![pair("A=B", "v".into())],
        vec![pair("A\0B", "v".into())],
        vec![pair("A", "v\0w".into())],
        vec![pair("DUP", "1".into()), pair("DUP", "2".into())],
    ] {
        assert!(encode_environment(&values).is_err(), "{values:?}");
    }
}

#[test]
fn duplicates_are_refused_among_many_entries() {
    let mut values = numbered(MAX_ENVIRONMENT_ENTRIES);
    values[MAX_ENVIRONMENT_ENTRIES - 1].0 = values[0].0.clone();
    assert!(encode_environment(&values).is_err());
}

#[test]
fn decode_refuses_an_oversize_count_without_reading_entries() {
    for count in [
        MAX_ENVIRONMENT_ENTRIES as u64 + 1,
        u32::MAX as u64,
        u64::MAX,
    ] {
        assert!(decode_environment(&header(count)).is_err(), "{count}");
    }
}

#[test]
fn decode_refuses_an_oversize_blob() {
    let mut bytes = header(0);
    bytes.resize(MAX_ENVIRONMENT_ENCODED_BYTES + 1, 0);
    assert!(decode_environment(&bytes).is_err());
}

#[test]
fn decode_refuses_oversize_lengths_before_reading_text() {
    let mut key = header(1);
    key.extend_from_slice(&((MAX_ENVIRONMENT_KEY_BYTES as u32) + 1).to_be_bytes());
    assert!(decode_environment(&key).is_err());
    let mut value = header(1);
    raw(&mut value, b"K");
    value.extend_from_slice(&((MAX_ENVIRONMENT_RECORD_BYTES as u32) + 1).to_be_bytes());
    assert!(decode_environment(&value).is_err());
    let mut huge = header(1);
    huge.extend_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode_environment(&huge).is_err());
}

#[test]
fn decode_refuses_malformed_and_non_canonical_input() {
    let good = blob(&[(b"A", b"1"), (b"B", b"2")]);
    assert!(decode_environment(&good).is_ok());
    let mut trailing = good.clone();
    trailing.push(0);
    let truncated = &good[..good.len() - 1];
    let mut magic = good.clone();
    magic[4] = 2;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("trailing", trailing),
        ("truncated", truncated.to_vec()),
        ("version", magic),
        ("empty input", Vec::new()),
        ("count beyond body", header(2)),
        ("empty key", blob(&[(b"", b"v")])),
        ("equals in key", blob(&[(b"A=B", b"v")])),
        ("duplicate key", blob(&[(b"A", b"1"), (b"A", b"2")])),
        ("nul in key", blob(&[(b"A\0", b"v")])),
        ("nul in value", blob(&[(b"A", b"v\0")])),
        ("non utf8 key", blob(&[(b"\xff", b"v")])),
        ("non utf8 value", blob(&[(b"A", b"\xc3\x28")])),
    ];
    for (name, bytes) in cases {
        assert!(decode_environment(&bytes).is_err(), "{name}");
    }
}

#[test]
fn decode_enforces_the_record_and_total_bounds() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 3;
    let bytes = encode_environment(&[sized(1, at)]).unwrap();
    assert_eq!(decode_environment(&bytes).unwrap(), vec![sized(1, at)]);
    let over = blob(&[(b"K", "v".repeat(at + 1).as_bytes())]);
    assert!(decode_environment(&over).is_err());
    let total = MAX_ENVIRONMENT_BYTES / 6 - 11;
    let entries: Vec<(Vec<u8>, Vec<u8>)> = (0..7u8)
        .map(|i| (vec![b'A' + i], vec![b'v'; total]))
        .collect();
    let refs: Vec<(&[u8], &[u8])> = entries.iter().map(|(k, v)| (&k[..], &v[..])).collect();
    assert!(
        decode_environment(&blob(&refs)).is_err(),
        "seven entries exceed the total"
    );
}
