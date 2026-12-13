#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The overall deadline of the environment receive: its shipped value and a frame that
//! completes late.
use super::environment_transfer::{digest_for, frames_of, small};
use crate::task_runtime::{
    Error,
    environment::{OVERALL_DEADLINE, receive_environment_within, within},
};
use hf_platform::task_runtime::channel::Channel;
use std::{
    fs::File,
    io::Write,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[test]
fn the_shipped_overall_deadline_is_fifteen_seconds() {
    assert_eq!(OVERALL_DEADLINE, Duration::from_secs(15));
}

#[test]
fn a_deadline_that_has_passed_is_a_timeout_and_an_open_one_is_not() {
    let now = Instant::now();
    assert!(matches!(
        within(Some(now - Duration::from_millis(1))),
        Err(Error::Poisoned)
    ));
    assert!(within(Some(now + Duration::from_secs(60))).is_ok());
    assert!(within(None).is_ok());
}

/// Sends every frame whole except the last, of which only `cut` bytes are sent. The rest is
/// withheld until `release` fires, which the test does once the receiver has finished, so the
/// outcome cannot depend on how the two threads are scheduled.
fn partial_last_frame(
    frames: Vec<Vec<u8>>,
    cut: usize,
) -> (Channel, mpsc::Sender<()>, JoinHandle<()>) {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let input = File::from(OwnedFd::from(reader));
    let output = input.try_clone().unwrap();
    let channel = Channel::new(input, output, 24580).unwrap();
    let (release, released) = mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let last = frames.len() - 1;
        for frame in &frames[..last] {
            writer.write_all(frame).unwrap();
        }
        writer.write_all(&frames[last][..cut]).unwrap();
        writer.flush().unwrap();
        let _ = released.recv_timeout(Duration::from_secs(60));
        // The rest may fail once the receiver has given up.
        let _ = writer.write_all(&frames[last][cut..]);
    });
    (channel, release, handle)
}

fn mid_frame_timeout(cut: usize) {
    let values = small();
    let (mut channel, release, handle) = partial_last_frame(frames_of(&values), cut);
    let result = receive_environment_within(
        &mut channel,
        &digest_for(&values),
        Duration::from_millis(400),
        std::time::Instant::now() + Duration::from_secs(5),
    );
    assert!(matches!(result, Err(Error::Poisoned)), "{result:?}");
    drop(channel);
    let _ = release.send(());
    handle.join().unwrap();
}

/// Guards the overall timeout while a frame is partly received. The check that follows a
/// completed frame is covered only by the direct `within` test above.
/// Only part of the length prefix of the last frame arrives.
#[test]
fn a_final_frame_whose_prefix_arrives_late_never_completes() {
    mid_frame_timeout(2);
}

/// The prefix arrives but only part of the body.
#[test]
fn a_final_frame_whose_body_arrives_late_never_completes() {
    mid_frame_timeout(40);
}
