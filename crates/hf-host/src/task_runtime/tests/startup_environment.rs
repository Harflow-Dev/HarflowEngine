#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The environment receive under both bounds: the shared startup deadline and its own overall
//! deadline from the first frame. Whichever expires first ends it.
use super::{
    cancel_subprocess::require_case,
    environment_transfer::{digest_for, frames_of, small},
    harness::channel_pair,
    startup_rig::secs,
};
use crate::task_runtime::{Error, environment::receive_environment_within, io};
use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Sends the first frame after `first`, then the rest after `gap`; send errors end it quietly.
fn sender(
    mut channel: hf_platform::task_runtime::channel::Channel,
    first: Duration,
    gap: Duration,
) -> JoinHandle<()> {
    let frames = frames_of(&small());
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(30);
        std::thread::sleep(first);
        for (index, frame) in frames.into_iter().enumerate() {
            if index == 1 {
                std::thread::sleep(gap);
            }
            if io::send(&mut channel, frame, end).is_err() {
                return;
            }
        }
    })
}
fn receive(overall: Duration, startup: Duration, first: Duration, gap: Duration) -> Duration {
    let values = small();
    let (tx, mut rx) = channel_pair();
    let handle = sender(tx, first, gap);
    let began = Instant::now();
    let result =
        receive_environment_within(&mut rx, &digest_for(&values), overall, began + startup);
    let elapsed = began.elapsed();
    assert!(matches!(result, Err(Error::Poisoned)), "{result:?}");
    drop(rx);
    handle.join().unwrap();
    elapsed
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn startup_ends_the_wait_for_a_first_frame_that_never_comes_in_time() {
    require_case(
        "task_runtime::tests::startup_environment::startup_ends_the_wait_for_a_first_frame_that_never_comes_in_time",
    );
    // The overall window has not started: only the shared deadline can end the wait.
    let elapsed = receive(secs(15.0), secs(1.0), secs(2.5), secs(0.0));
    assert!(elapsed >= secs(0.9) && elapsed < secs(2.4), "{elapsed:?}");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn startup_ends_a_stalled_transfer_before_the_overall_deadline() {
    require_case(
        "task_runtime::tests::startup_environment::startup_ends_a_stalled_transfer_before_the_overall_deadline",
    );
    // The first frame arrives at once; the next one 3 s later. Startup (1.2 s) is first.
    let elapsed = receive(secs(15.0), secs(1.2), secs(0.0), secs(3.0));
    assert!(elapsed >= secs(1.1) && elapsed < secs(2.9), "{elapsed:?}");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_overall_deadline_ends_a_stalled_transfer_before_startup() {
    require_case(
        "task_runtime::tests::startup_environment::the_overall_deadline_ends_a_stalled_transfer_before_startup",
    );
    // 0.6 s from the first frame, while the shared deadline is 20 s away.
    let elapsed = receive(secs(0.6), secs(20.0), secs(0.0), secs(3.0));
    assert!(elapsed >= secs(0.5) && elapsed < secs(2.9), "{elapsed:?}");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_transfer_inside_both_bounds_completes_after_the_overall_start() {
    require_case(
        "task_runtime::tests::startup_environment::a_transfer_inside_both_bounds_completes_after_the_overall_start",
    );
    let values = small();
    let (tx, mut rx) = channel_pair();
    let handle = sender(tx, secs(0.3), secs(0.4));
    let began = Instant::now();
    let received =
        receive_environment_within(&mut rx, &digest_for(&values), secs(5.0), began + secs(10.0))
            .expect("transfer");
    assert_eq!(received, values);
    assert!(began.elapsed() >= secs(0.6));
    handle.join().unwrap();
}
