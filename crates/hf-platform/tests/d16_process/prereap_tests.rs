use hf_domain::process::ProcessIdentity;

use super::prereap::{Sample, classify};

const BOOT: &str = "12345678-1234-4234-8234-123456789abc";
const OTHER_BOOT: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const LIVE: u32 = 2;
const ZOMBIE: u32 = 5;

#[expect(clippy::unwrap_used, reason = "constant valid identity fixture")]
fn identity() -> ProcessIdentity {
    ProcessIdentity::new(800, 123, 456_789, BOOT.into()).unwrap()
}

fn sample(status: u32) -> Sample {
    Sample {
        pid: 800,
        sec: 123,
        micros: 456_789,
        uid: 503,
        parent: 700,
        status,
    }
}

fn classify_pair(
    before_boot: Option<&str>,
    after_boot: Option<&str>,
    parent_before: bool,
    parent_after: bool,
    first: Option<Sample>,
    second: Option<Sample>,
    timely: bool,
) -> &'static str {
    classify(
        &identity(),
        700,
        before_boot,
        after_boot,
        parent_before,
        parent_after,
        first,
        second,
        timely,
    )
}

fn assert_classifies(
    boots: (Option<&str>, Option<&str>),
    parents: (bool, bool),
    records: (Option<Sample>, Option<Sample>),
    timely: bool,
    expected: &str,
) {
    assert_eq!(
        classify_pair(
            boots.0, boots.1, parents.0, parents.1, records.0, records.1, timely
        ),
        expected
    );
}

#[test]
fn exact_zombie_pair_is_positive_and_live_pair_is_pending() {
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            true,
            true,
            Some(sample(ZOMBIE)),
            Some(sample(ZOMBIE)),
            true
        ),
        "exited zombie"
    );
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            true,
            true,
            Some(sample(LIVE)),
            Some(sample(LIVE)),
            true
        ),
        "pending live"
    );
}

#[test]
fn exact_live_to_zombie_transition_remains_pending() {
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            true,
            true,
            Some(sample(LIVE)),
            Some(sample(ZOMBIE)),
            true
        ),
        "pending transition"
    );
}

#[test]
fn ordinary_live_status_differences_remain_pending_and_zombie_to_live_is_unknown() {
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            true,
            true,
            Some(sample(ZOMBIE)),
            Some(sample(LIVE)),
            true
        ),
        "unknown status"
    );
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            true,
            true,
            Some(sample(1)),
            Some(sample(LIVE)),
            true
        ),
        "pending live"
    );
}

#[test]
fn normalized_boot_and_missing_controller_relationship_are_checked() {
    let upper = BOOT.to_ascii_uppercase();
    assert_eq!(
        classify_pair(
            Some(&upper),
            Some(BOOT),
            true,
            true,
            Some(sample(ZOMBIE)),
            Some(sample(ZOMBIE)),
            true
        ),
        "exited zombie"
    );
    assert_eq!(
        classify_pair(
            Some(BOOT),
            Some(BOOT),
            false,
            false,
            Some(sample(ZOMBIE)),
            Some(sample(ZOMBIE)),
            true
        ),
        "unknown parent"
    );
}

#[test]
fn each_returned_identity_field_mismatch_is_unknown() {
    let mut variants = [sample(ZOMBIE); 6];
    variants[0].pid += 1;
    variants[1].sec += 1;
    variants[2].micros += 1;
    variants[3].uid += 1;
    variants[4].parent += 1;
    variants[5].status = 99;
    for (index, bad) in variants.into_iter().enumerate() {
        for (first, second) in [
            (Some(bad), Some(sample(ZOMBIE))),
            (Some(sample(ZOMBIE)), Some(bad)),
        ] {
            let result = classify_pair(Some(BOOT), Some(BOOT), true, true, first, second, true);
            assert!(result.starts_with("unknown "), "field {index}: {result}");
        }
    }
    let result = classify_pair(
        Some(BOOT),
        Some(BOOT),
        true,
        true,
        Some(sample(ZOMBIE)),
        Some({
            let mut s = sample(ZOMBIE);
            s.parent += 1;
            s
        }),
        true,
    );
    assert_eq!(result, "unknown parent");
}

#[test]
fn unavailable_boot_bookends_are_unknown() {
    for boots in [
        (Some(BOOT), Some(OTHER_BOOT)),
        (None, Some(BOOT)),
        (Some(BOOT), None),
        (None, None),
    ] {
        assert_classifies(
            boots,
            (true, true),
            (Some(sample(ZOMBIE)), Some(sample(ZOMBIE))),
            true,
            "unknown boot",
        );
    }
}

#[test]
fn unavailable_parent_bookends_are_unknown() {
    for parents in [(false, true), (true, false)] {
        assert_classifies(
            (Some(BOOT), Some(BOOT)),
            parents,
            (Some(sample(ZOMBIE)), Some(sample(ZOMBIE))),
            true,
            "unknown parent",
        );
    }
}

#[test]
fn missing_bsdinfo_is_pending_but_expired_deadline_is_unknown() {
    for records in [
        (None, None),
        (Some(sample(ZOMBIE)), None),
        (None, Some(sample(ZOMBIE))),
    ] {
        assert_classifies(
            (Some(BOOT), Some(BOOT)),
            (true, true),
            records,
            true,
            "pending bsdinfo-unavailable",
        );
    }
    assert_classifies(
        (Some(BOOT), Some(BOOT)),
        (true, true),
        (None, None),
        false,
        "unknown deadline",
    );
}

#[test]
fn only_sealed_original_role_words_reach_pre_reap_probe() {
    use super::policy::Role;
    use super::server::pre_reap_role;
    assert_eq!(pre_reap_role(false, &["pre-reap", "writer"]), None);
    assert_eq!(
        pre_reap_role(true, &["pre-reap", "writer"]),
        Some(Role::Writer)
    );
    assert_eq!(
        pre_reap_role(true, &["pre-reap", "owner"]),
        Some(Role::Owner)
    );
    for words in [
        &["pre-reap", "fake"][..],
        &["pre-reap", "800"][..],
        &["pre-reap", "writer", "extra"][..],
        &["pre-reap"][..],
    ] {
        assert_eq!(pre_reap_role(true, words), None);
    }
}
