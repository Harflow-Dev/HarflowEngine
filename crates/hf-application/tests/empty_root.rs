#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The one empty-root predicate (`root_is_empty`), the reserved names of both engines, and
//! the state classification built on them: this engine's own lock files are an empty root,
//! every other entry, including the other engine's lock and layout names, is not.
use hf_application::ctl::state_inspect::{
    EmptyVerdict, OWN_LOCKS, RootClass, StateCodecPort, StateObserverPort, StorePolicy,
    classify_root, reserved_store_name, root_is_empty,
};
use hf_domain::ctl::{
    inspect::{
        EntryKind, InspectReason, InspectStatus, JournalDecode, MarkerDecode, RootEntry, RootFacts,
        RootStat,
    },
    state_root::StateRoot,
};

fn entry(name: &str, kind: EntryKind) -> RootEntry {
    RootEntry {
        name: name.into(),
        kind,
        empty_directory: kind == EntryKind::Directory,
    }
}
fn file(name: &str) -> RootEntry {
    entry(name, EntryKind::File)
}
fn verdict(entries: &[RootEntry]) -> EmptyVerdict {
    root_is_empty(entries, false)
}

#[test]
#[allow(clippy::too_many_lines)] // one table, one row per line group
fn the_empty_table() {
    use EmptyVerdict::{Empty, InvalidMarker, NotEmpty};
    let table: Vec<(&str, Vec<RootEntry>, bool, EmptyVerdict)> = vec![
        ("none", vec![], false, Empty),
        ("store.lock only", vec![file("store.lock")], false, Empty),
        ("io.lock only", vec![file("io.lock")], false, Empty),
        (
            "both own locks",
            vec![file("store.lock"), file("io.lock")],
            false,
            Empty,
        ),
        (
            "own lock as a directory",
            vec![entry("store.lock", EntryKind::Directory)],
            false,
            InvalidMarker,
        ),
        (
            "own lock as a symlink or another kind",
            vec![entry("io.lock", EntryKind::Other)],
            false,
            InvalidMarker,
        ),
        (
            "python lock name",
            vec![file(".harflow-store.lock")],
            false,
            NotEmpty,
        ),
        (
            "python lock name as a directory",
            vec![entry(".harflow-store.lock", EntryKind::Directory)],
            false,
            NotEmpty,
        ),
        (
            "python pending name",
            vec![file(".harflow-store.json.pending")],
            false,
            NotEmpty,
        ),
        (
            "legacy layout",
            [
                "workflows",
                "workflow-runs",
                "workflow-leases",
                "workflow-owners",
            ]
            .iter()
            .map(|name| entry(name, EntryKind::Directory))
            .collect(),
            false,
            NotEmpty,
        ),
        (
            "legacy layout and own locks",
            vec![
                entry("workflows", EntryKind::Directory),
                file("store.lock"),
                file("io.lock"),
            ],
            false,
            NotEmpty,
        ),
        ("stray file", vec![file("stray.txt")], false, NotEmpty),
        (
            "stray file beside own locks",
            vec![file("store.lock"), file("stray.txt"), file("io.lock")],
            false,
            NotEmpty,
        ),
        (
            "stray directory",
            vec![entry("tasks", EntryKind::Directory)],
            false,
            NotEmpty,
        ),
        (
            "only the sqlite shared-memory index",
            vec![file("store.sqlite3-shm")],
            false,
            NotEmpty,
        ),
        (
            "own locks with a truncated listing",
            vec![file("store.lock"), file("io.lock")],
            true,
            NotEmpty,
        ),
        (
            "no entries with a truncated listing",
            vec![],
            true,
            NotEmpty,
        ),
        (
            "an invalid own lock wins over a stray entry that follows it",
            vec![entry("store.lock", EntryKind::Directory), file("stray")],
            false,
            InvalidMarker,
        ),
    ];
    for (name, entries, truncated, expected) in table {
        assert_eq!(root_is_empty(&entries, truncated), expected, "{name}");
    }
}

#[test]
fn the_own_lock_names_are_exactly_the_two_this_engine_creates() {
    assert_eq!(OWN_LOCKS, ["store.lock", "io.lock"]);
    for name in OWN_LOCKS {
        assert_eq!(verdict(&[file(name)]), EmptyVerdict::Empty, "{name}");
    }
    // A prefix or a case variant is a different name.
    for name in ["store.lock.bak", "Store.lock", "store.lock ", "io.lock~"] {
        assert_eq!(verdict(&[file(name)]), EmptyVerdict::NotEmpty, "{name}");
    }
}

#[test]
fn reserved_names_cover_both_engines_and_never_the_own_locks() {
    for name in [
        "store.sqlite3",
        "store.sqlite3-wal",
        "store.sqlite3-shm",
        "store.identity",
        "store.watermark",
        "store.fence",
        "store.wal-acceptance",
        "store.recovery",
        "store.recovery.tmp",
        ".harflow-store.lock",
        ".harflow-store.json",
        ".harflow-store.json.pending",
        ".harflow-recovery.json",
        ".harflow-recovery.json.pending",
        "workflows",
        "workflow-runs",
        "workflow-leases",
        "workflow-owners",
        "tasks",
    ] {
        assert!(reserved_store_name(name), "{name}");
    }
    for name in ["store.lock", "io.lock", "stray.txt", "notes", "backup"] {
        assert!(!reserved_store_name(name), "{name}");
    }
}

struct Facts(RootFacts);
impl StateObserverPort for Facts {
    fn observe(&self, _: &StateRoot) -> RootFacts {
        self.0.clone()
    }
}
/// Files-only roots never reach the codec.
struct NoCodec;
impl StateCodecPort for NoCodec {
    fn decode_marker(&self, _: &[u8]) -> MarkerDecode {
        panic!("a root without marker bytes decodes no marker");
    }
    fn decode_journal(&self, _: &[u8], _: &StateRoot) -> JournalDecode {
        panic!("a root without journal bytes decodes no journal");
    }
}
fn class(entries: Vec<RootEntry>, truncated: bool) -> RootClass {
    let mut facts = RootFacts::without_files(RootStat::Present);
    facts.entries = entries;
    facts.entries_truncated = truncated;
    let policy = StorePolicy {
        schema_version: 9,
        application_id: 1,
    };
    classify_root(
        &Facts(facts),
        &NoCodec,
        policy,
        &StateRoot::from_normalized("/state".into()),
    )
}
fn refusal(class: RootClass) -> (InspectStatus, InspectReason) {
    match class {
        RootClass::Refused(inspection) => (inspection.status, inspection.reason),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn the_classifier_uses_the_predicate_for_every_root_without_a_marker() {
    assert_eq!(class(vec![], false), RootClass::Empty);
    assert_eq!(
        class(vec![file("store.lock"), file("io.lock")], false),
        RootClass::Empty,
        "the engine's own locks are an empty root"
    );
    let incompatible = |reason| (InspectStatus::Incompatible, reason);
    for (name, entries, truncated, reason) in [
        (
            "python lock",
            vec![file(".harflow-store.lock")],
            false,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "python pending marker",
            vec![file(".harflow-store.json.pending")],
            false,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "legacy layout",
            [
                "workflows",
                "workflow-runs",
                "workflow-leases",
                "workflow-owners",
            ]
            .iter()
            .map(|name| entry(name, EntryKind::Directory))
            .collect(),
            false,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "stray file",
            vec![file("stray")],
            false,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "own locks, truncated",
            vec![file("store.lock")],
            true,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "own lock as a directory",
            vec![entry("store.lock", EntryKind::Directory)],
            false,
            InspectReason::InvalidMarker,
        ),
    ] {
        assert_eq!(
            refusal(class(entries, truncated)),
            incompatible(reason),
            "{name}"
        );
    }
}

#[test]
fn a_missing_root_is_absent_and_unsafe_or_unreadable_roots_are_refused() {
    let observe = |stat| {
        classify_root(
            &Facts(RootFacts::without_files(stat)),
            &NoCodec,
            StorePolicy {
                schema_version: 9,
                application_id: 1,
            },
            &StateRoot::from_normalized("/state".into()),
        )
    };
    assert_eq!(observe(RootStat::Missing), RootClass::Absent);
    assert_eq!(
        refusal(observe(RootStat::Unsafe)),
        (InspectStatus::Incompatible, InspectReason::UnsafeRoot)
    );
    assert_eq!(
        refusal(observe(RootStat::Unreadable)),
        (
            InspectStatus::Incompatible,
            InspectReason::InfrastructureUnavailable
        )
    );
}
