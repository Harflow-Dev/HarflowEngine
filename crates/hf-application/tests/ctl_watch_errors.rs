#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task-list-watch`: what each watch failure reports, at qualify time and at poll time.
mod ctl_watch_support;
mod task_reads_support;

use ctl_watch_support::{Sessions, run, unavailable, wait};
use hf_application::{
    ctl::task_reads::{ReadError, StoreFailure},
    task_watch::{WatchError, cursor_message},
};
use hf_domain::{
    ctl::{caller::RefusalKind, inspect::InspectReason},
    task_watch::{WatchReason, WatchResult},
};
use task_reads_support::{NONE_MARKERS, World};

fn incompatible() -> StoreFailure {
    StoreFailure::Incompatible {
        reason: InspectReason::NewerStore,
        message: "newer".to_owned(),
    }
}

/// Every `WatchError` and what it reports.
fn table() -> Vec<(WatchError, Result<WatchResult, ReadError>)> {
    let busy = || Err(ReadError::Store(StoreFailure::Busy));
    vec![
        (
            WatchError::InvalidCursor(cursor_message::ROOT),
            Err(ReadError::Coded {
                code: "task_list_watch_cursor_invalid",
                message: cursor_message::ROOT.to_owned(),
            }),
        ),
        (WatchError::StateBusy, busy()),
        (WatchError::DeadlineExceeded, busy()),
        (WatchError::Cancelled, busy()),
        (
            WatchError::StateIncompatible(incompatible()),
            Err(ReadError::Store(incompatible())),
        ),
        (
            WatchError::ControlUnavailable,
            Ok(unavailable(WatchReason::ObservationUnavailable)),
        ),
        (
            WatchError::Preparing,
            Err(ReadError::Refused(RefusalKind::Undecidable)),
        ),
        (
            WatchError::Refused,
            Err(ReadError::Refused(RefusalKind::Undecidable)),
        ),
        (
            WatchError::InvalidWait,
            Err(ReadError::InvalidParams(
                "--wait-seconds must be 0..30".to_owned(),
            )),
        ),
    ]
}

#[test]
fn each_watch_error_maps_the_same_at_qualify_time_and_at_poll_time() {
    for (error, expected) in table() {
        let world = World::new();
        let sessions = Sessions::new(&world);
        *sessions.open.borrow_mut() = Some(Err(error.clone()));
        assert_eq!(
            run(&world, &sessions, NONE_MARKERS, &wait(None)),
            expected,
            "qualify: {error:?}"
        );
        assert_eq!(world.calls("snapshot"), 0, "{error:?}");

        let world = World::new();
        let sessions = Sessions::new(&world);
        *sessions.reply.borrow_mut() = Some(Err(error.clone()));
        assert_eq!(
            run(&world, &sessions, NONE_MARKERS, &wait(None)),
            expected,
            "poll: {error:?}"
        );
    }
}

#[test]
fn a_root_that_vanished_before_the_open_is_state_missing() {
    let world = World::new();
    let sessions = Sessions::new(&world);
    *sessions.open.borrow_mut() = Some(Ok(false));
    assert_eq!(
        run(&world, &sessions, NONE_MARKERS, &wait(None)),
        Ok(unavailable(WatchReason::StateMissing))
    );
    assert_eq!(world.calls("snapshot"), 0);
}
