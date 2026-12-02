#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The engine-private evidence archive: version 2 encoding, version 1 compatibility, strict
//! canonical decoding, and the final-scan marker.
mod survivor_support;
use hf_domain::process::ProcessIdentity;
use hf_interfaces::survivor::{
    ARCHIVE_LIMIT, Coverage, archive_matches, extend_archive, extend_archive_with, project_binding,
    record_final_scan,
};
use serde_json::{Value, json};
use survivor_support::*;

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn matches(bytes: &[u8]) -> bool {
    archive_matches(bytes, &root(), GENERATION)
}

fn one_item() -> (ProcessIdentity, Vec<u8>) {
    let root = root();
    let bytes = extend_archive(None, &root, GENERATION, vec![attribution(&root, 100)]).unwrap();
    (root, bytes)
}

fn mutate(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value = parsed(bytes);
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

/// Whether a terminal read of these stored bytes reports usable evidence.
fn usable(bytes: &[u8]) -> bool {
    let binding = bound("running", Some(bytes.to_vec()));
    let report = project_binding(&binding, false, |_| None, || Some(100)).unwrap();
    !reasons(&report).contains(&"evidence_unavailable".to_owned())
}

#[test]
fn writes_are_version_2_and_agree_with_the_independent_encoding() {
    let (root, bytes) = one_item();
    assert_eq!(parsed(&bytes)["v"], 2);
    let expected = v2_bytes(&root, GENERATION, &[attribution(&root, 100)], &[], None);
    assert_eq!(bytes, expected);
    assert!(matches(&bytes));
}

#[test]
fn version_1_archive_decodes_and_is_rewritten_as_version_2() {
    let root = root();
    let v1 = v1_bytes(&root, GENERATION, &[attribution(&root, 100)], false);
    assert!(matches(&v1));
    assert!(usable(&v1));
    let rewritten = extend_archive(Some(&v1), &root, GENERATION, vec![]).unwrap();
    let value = parsed(&rewritten);
    assert_eq!(value["v"], 2);
    assert_eq!(value["reasons"], json!([]));
    assert_eq!(value["final_scan"], Value::Null);
    assert_eq!(value["rows"].as_array().unwrap().len(), 1);
    assert!(matches(&rewritten));
    assert_eq!(
        extend_archive(Some(&rewritten), &root, GENERATION, vec![]),
        None
    );
}

#[test]
fn version_1_truncation_flag_becomes_the_stored_truncation_reason() {
    let root = root();
    let v1 = v1_bytes(&root, GENERATION, &[], true);
    assert!(matches(&v1));
    let rewritten = extend_archive(Some(&v1), &root, GENERATION, vec![]).unwrap();
    assert_eq!(
        parsed(&rewritten)["reasons"],
        json!(["collection_truncated"])
    );
}

#[test]
fn version_1_rejects_what_it_could_never_carry() {
    let root = root();
    let v1 = v1_bytes(&root, GENERATION, &[attribution(&root, 100)], false);
    assert!(!matches(&mutate(&v1, |v| v["truncated"] = json!("yes"))));
    assert!(!matches(&mutate(&v1, |v| {
        v["reasons"] = json!([]);
    })));
    assert!(!matches(&mutate(&v1, |v| {
        v["final_scan"] = Value::Null;
    })));
}

#[test]
fn only_the_two_collection_reasons_are_stored_in_sorted_order() {
    let root = root();
    for (coverage, expected) in [
        (Coverage::default(), json!([])),
        (
            Coverage {
                truncated: true,
                incomplete: false,
            },
            json!(["collection_truncated"]),
        ),
        (
            Coverage {
                truncated: false,
                incomplete: true,
            },
            json!(["collection_incomplete"]),
        ),
        (
            Coverage {
                truncated: true,
                incomplete: true,
            },
            json!(["collection_incomplete", "collection_truncated"]),
        ),
    ] {
        let bytes = extend_archive_with(
            None,
            &root,
            GENERATION,
            vec![attribution(&root, 100)],
            coverage,
        )
        .unwrap();
        assert_eq!(parsed(&bytes)["reasons"], expected, "{coverage:?}");
    }
}

#[test]
fn stored_reasons_are_sticky_across_later_extensions() {
    let root = root();
    let first = extend_archive_with(
        None,
        &root,
        GENERATION,
        vec![],
        Coverage {
            truncated: true,
            incomplete: false,
        },
    )
    .unwrap();
    let second = extend_archive_with(
        Some(&first),
        &root,
        GENERATION,
        vec![attribution(&root, 100)],
        Coverage::default(),
    )
    .unwrap();
    assert_eq!(parsed(&second)["reasons"], json!(["collection_truncated"]));
}

#[test]
fn non_canonical_bytes_are_refused_everywhere() {
    let (root, bytes) = one_item();
    let value = parsed(&bytes);
    let mut with_newline = bytes.clone();
    with_newline.push(b'\n');
    let mut with_prefix = b" ".to_vec();
    with_prefix.extend_from_slice(&bytes);
    let cases = [
        serde_json::to_vec_pretty(&value).unwrap(),
        with_newline,
        with_prefix,
        b"{}".to_vec(),
        b"null".to_vec(),
        Vec::new(),
    ];
    for bad in cases {
        assert!(!matches(&bad), "{}", String::from_utf8_lossy(&bad));
        assert!(!usable(&bad));
        assert_eq!(extend_archive(Some(&bad), &root, GENERATION, vec![]), None);
    }
    let v1 = v1_bytes(&root, GENERATION, &[], false);
    assert!(!matches(&serde_json::to_vec_pretty(&parsed(&v1)).unwrap()));
}

#[test]
fn reasons_that_are_unsorted_duplicated_unknown_or_not_storable_are_refused() {
    let (_, bytes) = one_item();
    for reasons in [
        json!(["collection_truncated", "collection_incomplete"]),
        json!(["collection_truncated", "collection_truncated"]),
        json!(["sampling_interval"]),
        json!(["final_scan_not_recorded"]),
        json!(["root_exited_unattributable"]),
        json!(["refresh_incomplete"]),
        json!(["evidence_unavailable"]),
        json!(["binding_unavailable"]),
        json!(["unknown_reason"]),
        json!([7]),
        json!("collection_truncated"),
        Value::Null,
    ] {
        let bad = mutate(&bytes, |v| v["reasons"] = reasons.clone());
        assert!(!matches(&bad), "{reasons}");
    }
    let missing = mutate(&bytes, |v| {
        v.as_object_mut().unwrap().remove("reasons");
    });
    assert!(!matches(&missing));
    let sorted = mutate(&bytes, |v| {
        v["reasons"] = json!(["collection_incomplete", "collection_truncated"]);
    });
    assert!(matches(&sorted));
}

#[test]
fn structure_violations_are_refused() {
    let (_, bytes) = one_item();
    for edit in [
        (|v: &mut Value| v["v"] = json!(3)) as fn(&mut Value),
        |v| v["v"] = json!(0),
        |v| v["generation"] = json!("0123456789ABCDEF0123456789ABCDEF"),
        |v| v["generation"] = json!("0123"),
        |v| v["rows"][0]["name"] = json!(""),
        |v| v["rows"][0]["name"] = json!("x".repeat(65)),
        |v| v["rows"][0]["name"] = json!("bad\nname"),
        |v| {
            let row = v["rows"][0].clone();
            v["rows"].as_array_mut().unwrap().push(row);
        },
        |v| v["rows"][0]["chain"][0]["after"]["zombie"] = json!(true),
        |v| v["rows"][0]["chain"][0]["after"]["ppid"] = json!(999),
        |v| v["root"]["pid"] = json!(201),
        |v| v["final_scan"] = json!({"at": 30}),
        |v| v["final_scan"] = json!("later"),
    ] {
        let bad = mutate(&bytes, edit);
        assert!(!matches(&bad), "{}", String::from_utf8_lossy(&bad));
    }
}

#[test]
fn final_scan_ordering_is_enforced_on_decode() {
    let (_, bytes) = one_item();
    // The newest recorded observation stamp is 22.
    for (at, sequence, accepted) in [
        (22, 23, true),
        (30, 30, true),
        (22, 22, false),
        (21, 23, false),
        (0, 30, false),
        (30, 0, false),
        (23, 22, false),
    ] {
        let bad = mutate(&bytes, |v| {
            v["final_scan"] = json!({"at": at, "sequence": sequence});
        });
        assert_eq!(matches(&bad), accepted, "at {at} sequence {sequence}");
    }
    let empty = extend_archive(None, &root(), GENERATION, vec![]).unwrap();
    for (at, sequence, accepted) in [(1, 1, true), (0, 1, false), (1, 0, false)] {
        let marked = mutate(&empty, |v| {
            v["final_scan"] = json!({"at": at, "sequence": sequence});
        });
        assert_eq!(matches(&marked), accepted, "{at} {sequence}");
    }
}

#[test]
fn archive_for_another_root_or_generation_never_matches() {
    let (root, bytes) = one_item();
    assert!(matches(&bytes));
    assert!(!archive_matches(
        &bytes,
        &identity(201, 300, BOOT),
        GENERATION
    ));
    assert!(!archive_matches(&bytes, &root, &"f".repeat(32)));
    assert!(!archive_matches(
        &bytes,
        &identity(200, 300, "12345678-1234-5678-1234-567812345678"),
        GENERATION
    ));
    assert!(!archive_matches(
        &vec![b' '; ARCHIVE_LIMIT + 1],
        &root,
        GENERATION
    ));
}

#[test]
fn final_scan_clamps_a_regressed_clock_after_the_latest_observation() {
    let (root, bytes) = one_item();
    for (now, at, sequence) in [(5, 22, 23), (22, 22, 23), (23, 23, 23), (1000, 1000, 1000)] {
        let marked = record_final_scan(Some(&bytes), &root, GENERATION, now).unwrap();
        assert_eq!(
            parsed(&marked)["final_scan"],
            json!({"at": at, "sequence": sequence}),
            "now {now}"
        );
        assert!(matches(&marked));
    }
}

#[test]
fn final_scan_is_refused_for_other_identities_repeats_and_damaged_archives() {
    let (root, bytes) = one_item();
    assert_eq!(
        record_final_scan(Some(&bytes), &identity(201, 300, BOOT), GENERATION, 100),
        None
    );
    assert_eq!(
        record_final_scan(Some(&bytes), &root, &"f".repeat(32), 100),
        None
    );
    assert_eq!(
        record_final_scan(Some(b"garbage"), &root, GENERATION, 100),
        None
    );
    let marked = record_final_scan(Some(&bytes), &root, GENERATION, 100).unwrap();
    assert_eq!(
        record_final_scan(Some(&marked), &root, GENERATION, 200),
        None
    );
}

#[test]
fn a_recorded_marker_freezes_the_archive() {
    let (root, bytes) = one_item();
    let marked = record_final_scan(Some(&bytes), &root, GENERATION, 100).unwrap();
    let fresh = vec![attribution(&root, 101)];
    assert_eq!(
        extend_archive(Some(&marked), &root, GENERATION, fresh.clone()),
        None
    );
    let coverage = Coverage {
        truncated: true,
        incomplete: true,
    };
    assert_eq!(
        extend_archive_with(Some(&marked), &root, GENERATION, fresh, coverage),
        None
    );
}

#[test]
fn a_zero_item_archive_is_created_for_the_marker() {
    let root = root();
    let marked = record_final_scan(None, &root, GENERATION, 500).unwrap();
    let value = parsed(&marked);
    assert_eq!(value["rows"], json!([]));
    assert_eq!(value["reasons"], json!([]));
    assert_eq!(value["final_scan"], json!({"at": 500, "sequence": 500}));
    assert!(matches(&marked));
    assert_eq!(
        marked,
        v2_bytes(&root, GENERATION, &[], &[], Some((500, 500)))
    );
    // A clock reading of zero still yields a valid positive marker.
    let zero = record_final_scan(None, &root, GENERATION, 0).unwrap();
    assert_eq!(parsed(&zero)["final_scan"], json!({"at": 1, "sequence": 1}));
    assert!(matches(&zero));
}

#[test]
fn archive_at_the_admission_limit_still_records_the_final_scan() {
    let root = root();
    let mut bytes: Option<Vec<u8>> = None;
    for index in 0..20 {
        let fresh = vec![fat(&root, index, 64)];
        if let Some(next) = extend_archive(bytes.as_deref(), &root, GENERATION, fresh) {
            bytes = Some(next);
        }
    }
    let bytes = bytes.unwrap();
    let value = parsed(&bytes);
    // Admission stopped on size before the item count or node limits, and said so.
    assert!(value["rows"].as_array().unwrap().len() < 16);
    assert_eq!(value["reasons"], json!(["collection_truncated"]));
    assert!(bytes.len() <= ARCHIVE_LIMIT - 256, "{}", bytes.len());
    assert!(bytes.len() > ARCHIVE_LIMIT - 256 - 1_100, "{}", bytes.len());
    let marked = record_final_scan(Some(&bytes), &root, GENERATION, 18_000_000_000_000_000_500)
        .expect("the reserved headroom holds the marker");
    assert!(marked.len() <= ARCHIVE_LIMIT);
    assert!(matches(&marked));
    assert!(parsed(&marked)["final_scan"].is_object());
}

#[test]
fn full_version_1_archive_cannot_take_a_marker_and_reads_show_it_unrecorded() {
    let root = root();
    let (v1, items) = full_v1(&root);
    assert!(matches(&v1));
    assert_eq!(
        record_final_scan(Some(&v1), &root, GENERATION, 18_000_000_000_000_000_500),
        None
    );
    // The archive stays readable: items kept, final scan reported as not recorded.
    let now = 18_000_000_000_000_001_000u64;
    let binding = bound("completed", Some(v1));
    let report = project_binding(&binding, true, |_| None, || Some(now)).unwrap();
    assert_eq!(report["final_scan"], Value::Null);
    assert_eq!(
        reasons(&report),
        [
            "final_scan_not_recorded",
            "refresh_incomplete",
            "root_exited_unattributable",
            "sampling_interval",
        ]
    );
    assert_eq!(report["items"].as_array().unwrap().len(), items.len());
    assert_contract(&report, "completed");
}
