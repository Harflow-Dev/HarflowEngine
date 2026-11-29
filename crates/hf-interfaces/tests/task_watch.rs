#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_application::task_watch::{WatchCodecPort, WatchError, cursor_message};
use hf_domain::task_watch::{WatchCursor, WatchReason, WatchResult, WatchState};
use hf_interfaces::{
    task_consumer::VersionLine,
    watch_codec::WatchJsonCodec,
    watch_consumer::{Qualification, WatchPermit, encode_result},
};

const ROOT: &str = "/tmp/harflow-fixture-home/.harflow";
const OS: &str = "darwin";
const ARCH: &str = "arm64";
fn line() -> VersionLine {
    VersionLine::new(0, 0).unwrap()
}

fn permit() -> WatchPermit {
    WatchPermit::qualify(
        include_bytes!("../../../tests/fixtures/contracts-v1/version-info.json"),
        Qualification {
            state_root: ROOT,
            os: OS,
            architecture: ARCH,
            version_line: line(),
        },
    )
    .unwrap()
}

#[test]
fn canonical_watch_documents_and_missing_capability_are_qualified_per_operation() {
    for (state, bytes) in [
        (
            "baseline",
            include_bytes!(
                "../../../tests/fixtures/contracts-v1/ctl-task-list-watch-baseline.json"
            )
            .as_slice(),
        ),
        (
            "changed",
            include_bytes!("../../../tests/fixtures/contracts-v1/ctl-task-list-watch-changed.json")
                .as_slice(),
        ),
        (
            "timeout",
            include_bytes!("../../../tests/fixtures/contracts-v1/ctl-task-list-watch-timeout.json")
                .as_slice(),
        ),
        (
            "reset",
            include_bytes!("../../../tests/fixtures/contracts-v1/ctl-task-list-watch-reset.json")
                .as_slice(),
        ),
        (
            "unavailable",
            include_bytes!(
                "../../../tests/fixtures/contracts-v1/ctl-task-list-watch-unavailable.json"
            )
            .as_slice(),
        ),
    ] {
        let handshake = permit();
        let document = handshake.consume(bytes).unwrap();
        assert_eq!(document.state(), Some(state), "{state}");
        assert_eq!(document.original_bytes(), bytes, "{state}");
    }
    for (name, bytes) in [
        ("cursor-invalid", include_bytes!("../../../tests/fixtures/contracts-v1/ctl-task-list-watch-cursor-invalid.json").as_slice()),
        ("direct-caller-refused", include_bytes!("../../../tests/fixtures/contracts-v1/ctl-task-list-watch-direct-caller-refused.json").as_slice()),
    ] {
        let document = permit().consume(bytes).unwrap();
        assert!(document.raw().get("error").is_some(), "{name}");
    }
    assert!(
        WatchPermit::qualify(
            include_bytes!(
                "../../../tests/fixtures/contracts-v1/invalid-s05-missing-task-list-watch.json"
            ),
            Qualification {
                state_root: ROOT,
                os: OS,
                architecture: ARCH,
                version_line: line()
            },
        )
        .is_err()
    );
}

#[test]
fn handshake_mutations_require_exact_identity_and_watch_capability() {
    let original: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../tests/fixtures/contracts-v1/version-info.json"
    ))
    .unwrap();
    for (path, value) in [
        ("state_root", serde_json::json!("/foreign")),
        ("os", serde_json::json!("linux")),
        ("architecture", serde_json::json!("x86_64")),
        (
            "capabilities",
            serde_json::json!(["ctl.v1", "version-info.v1"]),
        ),
    ] {
        let mut changed = original.clone();
        changed[path] = value;
        assert!(
            WatchPermit::qualify(
                &serde_json::to_vec(&changed).unwrap(),
                Qualification {
                    state_root: ROOT,
                    os: OS,
                    architecture: ARCH,
                    version_line: line(),
                }
            )
            .is_err(),
            "{path}"
        );
    }
    let mut additive = original;
    additive["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("future.extra.v1"));
    assert!(
        WatchPermit::qualify(
            &serde_json::to_vec(&additive).unwrap(),
            Qualification {
                state_root: ROOT,
                os: OS,
                architecture: ARCH,
                version_line: line(),
            }
        )
        .is_ok()
    );
}

#[test]
fn cursor_codec_rejects_wrong_scope_root_and_non_integer_or_overflow_scalars() {
    let codec = WatchJsonCodec;
    let valid = WatchCursor {
        root: "a".repeat(32),
        epoch: "b".repeat(32),
        revision: i64::MAX,
    };
    let encoded = codec.encode(&valid).unwrap();
    assert_eq!(codec.decode(&encoded, &valid.root).unwrap(), valid);
    assert_eq!(
        codec.decode(&encoded, &"c".repeat(32)),
        Err(WatchError::InvalidCursor(cursor_message::ROOT))
    );
    for (cursor, message) in [
        ("not-base64", cursor_message::ENCODING),
        ("é", cursor_message::ENCODING),
        ("", cursor_message::SIZE),
        (&*"x".repeat(2049), cursor_message::SIZE),
    ] {
        assert_eq!(
            codec.decode(cursor, &valid.root),
            Err(WatchError::InvalidCursor(message))
        );
    }
    for cursor in [
        "eyJ2IjoxLCJzY29wZSI6InRhc2stbGlzdC13YXRjaC52MSIsInJvb3QiOiJhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYSIsImVwb2NoIjoiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmIiLCJyZXZpc2lvbiI6dHJ1ZX0=",
        "eyJ2IjoxLCJzY29wZSI6InRhc2stbGlzdC13YXRjaC52MSIsInJvb3QiOiJhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYSIsImVwb2NoIjoiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmIiLCJyZXZpc2lvbiI6OTIyMzM3MjAzNjg1NDc3NTgwOH0=",
        "eyJ2IjoxLCJzY29wZSI6InRhc2stbGlzdC13YXRjaC52MSIsInJvb3QiOiJhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYSIsImVwb2NoIjoiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmIiLCJyZXZpc2lvbiI6LTF9",
    ] {
        assert_eq!(
            codec.decode(cursor, &valid.root),
            Err(WatchError::InvalidCursor(cursor_message::FIELDS))
        );
    }
}

#[test]
fn cursor_codec_accepts_padded_base64_in_either_alphabet_and_refuses_unpadded() {
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
    };
    let codec = WatchJsonCodec;
    let root = "a".repeat(32);
    // A revision whose JSON length is not a multiple of three, so the encoding is padded.
    let json = (0..10)
        .map(|revision| {
            serde_json::to_vec(&serde_json::json!({
                "v": 1, "scope": "task-list-watch.v1", "root": root,
                "epoch": "b".repeat(32), "revision": revision,
            }))
            .unwrap()
        })
        .find(|bytes| bytes.len() % 3 != 0)
        .unwrap();
    for padded in [URL_SAFE.encode(&json), STANDARD.encode(&json)] {
        assert!(padded.ends_with('='));
        assert!(codec.decode(&padded, &root).is_ok(), "{padded}");
    }
    let mixed = STANDARD.encode(&json).replace('+', "-");
    assert!(codec.decode(&mixed, &root).is_ok());
    assert_eq!(
        codec.decode(&URL_SAFE_NO_PAD.encode(&json), &root),
        Err(WatchError::InvalidCursor(cursor_message::ENCODING))
    );
}

#[test]
fn cursor_codec_decodes_payloads_whose_encodings_differ_between_alphabets() {
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE},
    };
    let codec = WatchJsonCodec;
    let root = "a".repeat(32);
    let expected = WatchCursor {
        root: root.clone(),
        epoch: "b".repeat(32),
        revision: 7,
    };
    // An ignored extra field whose '?' and '>' bytes land on sextets 63 and 62 (`/` and `+`
    // in the standard alphabet, `_` and `-` in the URL-safe one) at any alignment.
    let json = serde_json::to_vec(&serde_json::json!({
        "v": 1, "scope": "task-list-watch.v1", "root": root,
        "epoch": "b".repeat(32), "revision": 7, "pad": "?>".repeat(8),
    }))
    .unwrap();
    let standard = STANDARD.encode(&json);
    let url_safe = URL_SAFE.encode(&json);
    assert_ne!(standard, url_safe);
    assert!(standard.contains('+') && standard.contains('/'));
    assert!(url_safe.contains('-') && url_safe.contains('_'));
    assert!(!url_safe.contains('+') && !url_safe.contains('/'));
    // Mixed alphabets: URL-safe `-` with standard `/`, and standard `+` with URL-safe `_`.
    let dash_slash = standard.replace('+', "-");
    let plus_underscore = standard.replace('/', "_");
    assert!(dash_slash.contains('-') && dash_slash.contains('/'));
    assert!(plus_underscore.contains('+') && plus_underscore.contains('_'));
    for cursor in [&standard, &url_safe, &dash_slash, &plus_underscore] {
        assert_eq!(
            codec.decode(cursor, &root),
            Ok(expected.clone()),
            "{cursor}"
        );
    }
}

#[test]
fn producer_result_mapping_enforces_state_cursor_and_reason_shape() {
    let cursor = WatchCursor {
        root: "a".repeat(32),
        epoch: "b".repeat(32),
        revision: 1,
    };
    let baseline = WatchResult {
        state: WatchState::Baseline,
        cursor: Some(WatchJsonCodec.encode(&cursor).unwrap()),
        reason: None,
    };
    let bytes = encode_result(&baseline, "0.0.10").unwrap();
    assert_eq!(permit().consume(&bytes).unwrap().state(), Some("baseline"));
    let missing = WatchResult {
        state: WatchState::Unavailable,
        cursor: None,
        reason: Some(WatchReason::StateMissing),
    };
    assert_eq!(
        permit()
            .consume(&encode_result(&missing, "0.0.10").unwrap())
            .unwrap()
            .state(),
        Some("unavailable")
    );
    assert!(encode_result(&baseline, "0.0.1").is_ok());
    let invalid = WatchResult {
        state: WatchState::Reset,
        cursor: Some("cursor".into()),
        reason: None,
    };
    assert!(encode_result(&invalid, "0.0.10").is_err());
}

/// Which refusal gives which text. The strings are HarflowMCP `task_list_watch.py` `_decode_cursor`
/// (line 99 size, 103 base64 or JSON failure, 115 fields, 117 root); `json.loads` failures are
/// `ValueError`, which line 102-103 catches together with the base64 errors.
#[test]
fn cursor_refusals_carry_the_contract_owners_messages() {
    use base64::{Engine, engine::general_purpose::URL_SAFE};
    assert_eq!(
        cursor_message::SIZE,
        "Cursor must be a UTF-8 string of at most 2048 bytes"
    );
    assert_eq!(cursor_message::ENCODING, "Cursor is not valid base64 JSON");
    assert_eq!(cursor_message::FIELDS, "Cursor fields are malformed");
    assert_eq!(
        cursor_message::ROOT,
        "Cursor belongs to another selected root"
    );
    let codec = WatchJsonCodec;
    let root = "a".repeat(32);
    let fields = |value: serde_json::Value| URL_SAFE.encode(serde_json::to_vec(&value).unwrap());
    let valid = serde_json::json!({"v": 1, "scope": "task-list-watch.v1", "root": root,
        "epoch": "b".repeat(32), "revision": 3});
    let other_root = serde_json::json!({"v": 1, "scope": "task-list-watch.v1",
        "root": "c".repeat(32), "epoch": "b".repeat(32), "revision": 3});
    let cases = [
        (String::new(), cursor_message::SIZE),
        ("x".repeat(2049), cursor_message::SIZE),
        ("!!!!".to_owned(), cursor_message::ENCODING),
        (URL_SAFE.encode(b"not json"), cursor_message::ENCODING),
        (URL_SAFE.encode([0xff, 0xfe]), cursor_message::ENCODING),
        (fields(serde_json::json!([1, 2])), cursor_message::FIELDS),
        (
            fields(serde_json::json!({"v": 2, "scope": "task-list-watch.v1"})),
            cursor_message::FIELDS,
        ),
        (fields(other_root), cursor_message::ROOT),
    ];
    for (cursor, message) in cases {
        assert_eq!(
            codec.decode(&cursor, &root),
            Err(WatchError::InvalidCursor(message)),
            "{cursor}"
        );
    }
    assert!(codec.decode(&fields(valid), &root).is_ok());
}
