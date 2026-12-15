#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Exercise idle-copy policy with entered-statement interrupt outcomes.
use crate::{
    PASSIVE_COPY_BUDGET, Store, WalMaintenance, WriterOptions,
    tests::{
        fixture_guard,
        lease::lease_port,
        wal_idle_tests::{deadline, distinct_fill, idle, noop, scratch_root},
    },
    wal_idle::hooks,
};
use std::{fs, path::Path, time::Duration};

fn assert_uncopied(root: &Path) {
    let (frames, copied) = noop(root);
    assert!(frames > 0 && copied == 0, "{frames} {copied}");
}

fn assert_last_value(store: &Store) {
    let rows = store
        .read_batch(&["distinct-0-63".into()], deadline())
        .unwrap();
    assert_eq!(rows[0].value[..4], [63; 4]);
}

#[test]
fn injected_short_budget_interruptions_do_not_enter_backoff() {
    let _guard = fixture_guard();
    let (_scratch, root) = scratch_root("idle-short-interrupts");
    distinct_fill(&root, 1);
    let store = Store::open_with(
        &root,
        crate::Limits::default(),
        deadline(),
        lease_port(),
        WriterOptions::owner_idle(),
    )
    .unwrap();
    let injection = hooks::interrupt_next(4);
    let before = hooks::entries();
    let short = Duration::from_millis(500);
    assert!(short < PASSIVE_COPY_BUDGET);
    for index in 1..=4 {
        assert_eq!(
            store.maintain_wal_with(deadline(), short).unwrap(),
            WalMaintenance::Interrupted
        );
        assert_eq!(hooks::entries(), before + index);
        assert_eq!(injection.remaining(), 4 - index);
        assert!(!store.wal_envelope_exceeded());
    }
    assert_uncopied(&root);
    let result = store.maintain_wal(deadline()).unwrap();
    assert!(
        matches!(result, WalMaintenance::Checkpointed { complete: true, .. }),
        "{result:?}"
    );
    assert_eq!(hooks::entries(), before + 5);
    assert!(!store.wal_envelope_exceeded());
    assert_last_value(&store);
}

#[test]
fn injected_full_budget_interruptions_allow_a_later_complete_copy() {
    let _guard = fixture_guard();
    let (_scratch, root) = scratch_root("idle-full-then-complete");
    distinct_fill(&root, 1);
    let budget = Duration::from_millis(1000);
    let store = idle(&root, budget, lease_port());
    let injection = hooks::interrupt_next(2);
    let before = hooks::entries();
    for index in 1..=2 {
        assert_eq!(
            store.maintain_wal(deadline()).unwrap(),
            WalMaintenance::Interrupted
        );
        assert_eq!(hooks::entries(), before + index);
        assert_eq!(injection.remaining(), 2 - index);
    }
    assert!(!store.wal_envelope_exceeded());
    assert_uncopied(&root);

    let result = store
        .maintain_wal_with(deadline(), PASSIVE_COPY_BUDGET)
        .unwrap();
    assert!(
        matches!(result, WalMaintenance::Checkpointed { complete: true, .. }),
        "{result:?}"
    );
    assert_eq!(hooks::entries(), before + 3);
    assert!(
        !store.wal_envelope_exceeded(),
        "a complete copy resets the state"
    );
    assert_last_value(&store);
}

#[test]
fn injected_full_budget_interruptions_enter_backoff_and_skip_the_next_tick() {
    let _guard = fixture_guard();
    let (_scratch, root) = scratch_root("idle-full-backoff");
    distinct_fill(&root, 1);
    let budget = Duration::from_millis(1000);
    let store = idle(&root, budget, lease_port());
    let injection = hooks::interrupt_next(3);
    let before = hooks::entries();
    for index in 1..=3 {
        assert_eq!(
            store.maintain_wal(deadline()).unwrap(),
            WalMaintenance::Interrupted
        );
        assert_eq!(hooks::entries(), before + index);
        assert_eq!(injection.remaining(), 3 - index);
    }
    assert!(store.wal_envelope_exceeded(), "the condition is recorded");
    assert_uncopied(&root);
    let main = fs::read(root.join("store.sqlite3")).unwrap();
    assert_eq!(
        store.maintain_wal(deadline()).unwrap(),
        WalMaintenance::Skipped,
        "idle maintenance pauses for the backoff"
    );
    assert_eq!(
        hooks::entries(),
        before + 3,
        "the skipped tick enters no statement"
    );
    assert_eq!(injection.remaining(), 0);
    assert_eq!(fs::read(root.join("store.sqlite3")).unwrap(), main);
    assert_last_value(&store);
}
