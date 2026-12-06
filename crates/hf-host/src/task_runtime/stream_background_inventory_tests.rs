#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn background_inventory_is_bounded_at_64_unique_ids() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    for index in 0..64 {
        let id = format!("task-{index}");
        stream.consume(&started(&id), &mut observation).unwrap();
        stream
            .consume(&update_completed(&id), &mut observation)
            .unwrap();
        stream
            .consume(&notify_completed(&id), &mut observation)
            .unwrap();
    }
    assert!(!stream.malformed());
    stream
        .consume(&started("task-overflow"), &mut observation)
        .unwrap();
    assert!(stream.malformed());
    assert!(observation.observation_gap);
}

#[test]
fn more_than_64_sequential_foreground_tasks_release_their_inventory() {
    let mut stream = background_stream();
    let mut observation = ExecutionObservation::default();
    init(&mut stream, &mut observation);
    for index in 0..80 {
        let id = format!("foreground-{index}");
        stream
            .consume(&foreground_started(&id), &mut observation)
            .unwrap();
        stream
            .consume(&update_completed(&id), &mut observation)
            .unwrap();
        stream
            .consume(&notify_completed(&id), &mut observation)
            .unwrap();
    }
    assert!(!stream.malformed());
    stream
        .consume(&started("background-still-available"), &mut observation)
        .unwrap();
    assert!(!stream.malformed());
}
