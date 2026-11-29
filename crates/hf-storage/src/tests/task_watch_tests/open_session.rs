#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The session the caller gate and the watch share: one open store, one shared lease.
use super::support::*;
use super::wait_lease::{exclusive, writer};
use crate::{Error, Limits, Store};
use hf_application::{
    ctl::task_reads::StoreFailure,
    task_watch::{TaskWatchPort, WatchError},
};
use hf_domain::{
    ctl::inspect::InspectReason,
    task_watch::{WatchReason, WatchResult, WatchState},
};
use std::{
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};

fn open<'a>(session: &'a crate::WatchSession<Codec, Clock>) -> crate::OpenWatch<'a, Codec, Clock> {
    session.open(deadline()).unwrap().expect("the root exists")
}

fn baseline(fixture: &Fixture) -> String {
    watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap()
}

fn replace_root(fixture: &Fixture) {
    fs::rename(fixture.root(), fixture.0.join("retired-store")).unwrap();
    Store::initialize_fixture(
        fixture.root(),
        Limits::default(),
        deadline(),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
}

fn unavailable(result: &WatchResult) -> bool {
    result.state == WatchState::Unavailable
        && result.cursor.is_none()
        && result.reason == Some(WatchReason::ObservationUnavailable)
}

fn wal_message() -> StoreFailure {
    StoreFailure::Incompatible {
        reason: InspectReason::InfrastructureUnavailable,
        message: "write-ahead log missing; the history cannot be trusted".to_owned(),
    }
}

#[test]
fn a_missing_root_opens_to_none_and_creates_nothing() {
    let fixture = Fixture::new("open-missing");
    let session = watch(&fixture.root(), Clock::default());
    assert!(session.open(deadline()).unwrap().is_none());
    assert!(!fixture.root().exists());
}

#[test]
fn the_gate_snapshot_closes_before_the_wait_and_the_lease_stays_held() {
    let fixture = Fixture::new("open-gate-then-wait");
    drop(fixture.initialize());
    let writer = writer(&fixture);
    let cursor = baseline(&fixture);
    let seen = Arc::new(Mutex::new(None));
    let clock = Clock::default();
    let (actor, root, out) = (writer.clone(), fixture.root(), seen.clone());
    clock.on_wait(move || {
        let store = actor.lock().unwrap();
        publish(&store, &[("during-wait", b"one")]);
        let round = store.checkpoint_passive(deadline()).unwrap();
        let exclusive = exclusive(&root, Duration::from_millis(100)).map(|_| ());
        *out.lock().unwrap() = Some((round.complete, exclusive));
    });
    let session = watch(&fixture.root(), clock);
    let open = open(&session);
    // The gate's read, on the session the watch continues on.
    open.snapshot(deadline(), |snapshot| {
        let _ = snapshot;
        Ok(())
    })
    .unwrap();
    let result = open.watch(&request(Some(cursor), 2), deadline()).unwrap();
    assert_eq!(result.state, WatchState::Changed);
    let (complete, exclusive) = seen.lock().unwrap().take().expect("the wait ran");
    assert!(complete, "no read transaction pins the log between polls");
    assert!(matches!(exclusive, Err(Error::Busy)), "{exclusive:?}");
}

#[test]
fn a_root_replaced_between_the_gate_and_the_first_poll_is_never_watched() {
    for with_cursor in [false, true] {
        let fixture = Fixture::new("open-replaced-first-poll");
        drop(fixture.initialize());
        let cursor = with_cursor.then(|| baseline(&fixture));
        let session = watch(&fixture.root(), Clock::default());
        let open = open(&session);
        open.snapshot(deadline(), |_| Ok(())).unwrap();
        replace_root(&fixture);
        let result = open.watch(&request(cursor, 1), deadline()).unwrap();
        assert!(unavailable(&result), "{with_cursor}: {result:?}");
        // A fresh session on the same path is the replacement, with its own epoch.
        let fresh = watch(&fixture.root(), Clock::default())
            .execute(&request(None, 0), deadline())
            .unwrap();
        assert_eq!(fresh.state, WatchState::Baseline);
    }
}

#[test]
fn a_missing_wal_is_state_incompatible_at_qualify_time_and_at_poll_time() {
    let fixture = Fixture::new("open-wal-missing");
    drop(fixture.initialize());
    let session = watch(&fixture.root(), Clock::default());
    let open = open(&session);
    fs::remove_file(fixture.root().join("store.sqlite3-wal")).unwrap();
    assert_eq!(
        open.watch(&request(None, 0), deadline()),
        Err(WatchError::StateIncompatible(wal_message()))
    );
    assert_eq!(
        watch(&fixture.root(), Clock::default())
            .open(deadline())
            .err(),
        Some(WatchError::StateIncompatible(wal_message()))
    );
}

#[test]
fn a_newer_marker_is_state_incompatible_with_the_newer_store_reason() {
    let fixture = Fixture::new("open-future-marker");
    let generation = fixture.initialize().identity().generation.clone();
    fs::write(
        fixture.root().join("store.identity"),
        format!("harflow-storage-2\n99\n{generation}\n"),
    )
    .unwrap();
    let error = watch(&fixture.root(), Clock::default())
        .open(deadline())
        .err();
    assert_eq!(
        error,
        Some(WatchError::StateIncompatible(StoreFailure::Incompatible {
            reason: InspectReason::NewerStore,
            message: InspectReason::NewerStore
                .message(hf_domain::ctl::inspect::InspectStatus::Incompatible),
        }))
    );
}

#[test]
fn an_unreadable_watermark_is_unavailable_at_poll_time_not_incompatible() {
    let fixture = Fixture::new("open-poll-unreadable");
    drop(fixture.initialize());
    let session = watch(&fixture.root(), Clock::default());
    let open = open(&session);
    fs::remove_file(fixture.root().join("store.watermark")).unwrap();
    let result = open.watch(&request(None, 0), deadline()).unwrap();
    assert!(unavailable(&result), "{result:?}");
}

#[test]
fn a_store_replaced_after_qualification_but_before_the_root_token_is_state_busy() {
    let fixture = Fixture::new("open-replaced-before-key");
    drop(fixture.initialize());
    let session = watch(&fixture.root(), Clock::default());
    let setup = deadline();
    let opened = session
        .retry_open(setup, || {
            crate::ReadSession::open(
                fixture.root(),
                Limits::default(),
                setup,
                crate::tests::lease::lease_port(),
            )
        })
        .unwrap();
    replace_root(&fixture);
    assert_eq!(
        session.keyed(opened, setup).err(),
        Some(WatchError::StateBusy)
    );
}
