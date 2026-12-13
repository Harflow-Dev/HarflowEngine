#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The digest-bound environment transfer through the real sender and receiver, and the
//! two deadlines that bound the receive.
use super::harness::channel_pair;
use crate::task_runtime::{
    EnvironmentSender, Error,
    environment::{receive_environment, receive_environment_within},
    io,
};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    environment::{MAX_ENVIRONMENT_BYTES, MAX_ENVIRONMENT_ENCODED_BYTES},
    ownership::Digest,
};
use hf_interfaces::task_runtime::{
    BlobChunk, CHUNK_BYTES, decode_chunk, encode_chunk, encode_environment,
};
use hf_platform::task_runtime::channel::Channel;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

type Pairs = Vec<(String, String)>;
type Frames = Vec<Vec<u8>>;

const LONG: Duration = Duration::from_secs(15);

fn digest_of(bytes: &[u8]) -> Digest {
    hf_storage::Sha256Digest.digest_parts(&[bytes])
}
fn near_bound() -> Pairs {
    let value = "v".repeat(MAX_ENVIRONMENT_BYTES / 6 - 11);
    ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|k| (k.to_string(), value.clone()))
        .collect()
}
fn many() -> Pairs {
    (0..4096)
        .map(|i| (format!("K{i:05}"), format!("value-{i}")))
        .collect()
}
/// A few chunks of ordinary values.
pub(super) fn small() -> Pairs {
    (0..3)
        .map(|i| (format!("K{i}"), "x".repeat(CHUNK_BYTES - 20)))
        .collect()
}
pub(super) fn frames_of(values: &Pairs) -> Frames {
    let mut sender = EnvironmentSender::new(values).unwrap();
    std::iter::from_fn(|| sender.next_frame().unwrap()).collect()
}
/// Frames for arbitrary bytes under their own digest, cut like the real sender's.
fn raw_frames(bytes: &[u8], digest: &Digest) -> Frames {
    bytes
        .chunks(CHUNK_BYTES)
        .enumerate()
        .map(|(i, part)| {
            chunk_frame(&BlobChunk {
                offset: (i * CHUNK_BYTES) as u32,
                total: bytes.len() as u32,
                digest: digest.clone(),
                bytes: part.to_vec(),
            })
        })
        .collect()
}
fn chunk_frame(chunk: &BlobChunk) -> Vec<u8> {
    let mut payload = vec![2];
    payload.extend(encode_chunk(chunk).unwrap());
    io::frame(payload)
}
fn edit(frame: &[u8], change: impl FnOnce(&mut BlobChunk)) -> Vec<u8> {
    let mut chunk = decode_chunk(&frame[5..]).unwrap();
    change(&mut chunk);
    chunk_frame(&chunk)
}
#[derive(Clone, Copy, Default)]
struct Pace {
    initial: Duration,
    gap: Duration,
    /// Closes the channel after the last frame instead of leaving it open.
    close: bool,
    /// Holds back every later frame until the receiver has finished, so the transfer cannot
    /// be buffered ahead of a slow-starting receiver.
    hold_after: Option<usize>,
}
/// Sends the frames on its own thread and hands the channel back, still open, when done.
fn send(
    mut channel: Channel,
    frames: Frames,
    pace: Pace,
    stop: Arc<AtomicBool>,
) -> JoinHandle<Option<Channel>> {
    std::thread::spawn(move || {
        std::thread::sleep(pace.initial);
        let end = Instant::now() + Duration::from_secs(60);
        for (i, frame) in frames.into_iter().enumerate() {
            if i > 0 {
                std::thread::sleep(pace.gap);
            }
            if pace.hold_after == Some(i) {
                let limit = Instant::now() + Duration::from_secs(60);
                while !stop.load(Ordering::Acquire) && Instant::now() < limit {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            if stop.load(Ordering::Acquire) || io::send(&mut channel, frame, end).is_err() {
                break;
            }
        }
        (!pace.close).then_some(channel)
    })
}
fn transfer(
    frames: Frames,
    expected: &Digest,
    within: Duration,
    pace: Pace,
) -> Result<Pairs, Error> {
    let (sender, mut receiver) = channel_pair();
    let stop = Arc::new(AtomicBool::new(false));
    let handle = send(sender, frames, pace, stop.clone());
    let result = receive_environment_within(
        &mut receiver,
        expected,
        within,
        Instant::now() + Duration::from_secs(5),
    );
    stop.store(true, Ordering::Release);
    // A sender blocked on a full socket fails once the receiving end is gone.
    drop(receiver);
    drop(handle.join().unwrap());
    result
}
fn assert_refused(result: Result<Pairs, Error>) {
    assert!(matches!(result, Err(Error::Refused)), "{result:?}");
}
pub(super) fn digest_for(values: &Pairs) -> Digest {
    digest_of(&encode_environment(values).unwrap())
}

#[test]
fn environments_up_to_the_bounds_arrive_intact() {
    for values in [Vec::new(), small(), many(), near_bound()] {
        let expected = digest_for(&values);
        let got = transfer(frames_of(&values), &expected, LONG, Pace::default());
        assert_eq!(got.unwrap(), values);
    }
}

#[test]
fn the_largest_environment_takes_the_chunked_path() {
    let values = near_bound();
    let frames = frames_of(&values);
    assert!(frames.len() > 40, "{}", frames.len());
    let total = encode_environment(&values).unwrap().len();
    assert!(total <= MAX_ENVIRONMENT_ENCODED_BYTES);
}

#[test]
fn a_truncated_transfer_is_refused() {
    let values = small();
    let mut frames = frames_of(&values);
    frames.pop();
    let pace = Pace {
        close: true,
        ..Pace::default()
    };
    assert_refused(transfer(frames, &digest_for(&values), LONG, pace));
}

#[test]
fn a_wrong_digest_is_refused() {
    let values = small();
    let other = digest_of(b"another environment");
    assert_refused(transfer(frames_of(&values), &other, LONG, Pace::default()));
}

#[test]
fn bytes_that_do_not_match_their_digest_are_refused() {
    let values = small();
    let expected = digest_for(&values);
    let mut bytes = encode_environment(&values).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert_refused(transfer(
        raw_frames(&bytes, &expected),
        &expected,
        LONG,
        Pace::default(),
    ));
}

#[test]
fn reordered_chunks_are_refused() {
    let values = small();
    let mut frames = frames_of(&values);
    frames.swap(0, 1);
    assert_refused(transfer(
        frames,
        &digest_for(&values),
        LONG,
        Pace::default(),
    ));
}

#[test]
fn a_changed_total_is_refused() {
    let values = small();
    let mut frames = frames_of(&values);
    frames[1] = edit(&frames[1], |chunk| chunk.total += 1);
    assert_refused(transfer(
        frames,
        &digest_for(&values),
        LONG,
        Pace::default(),
    ));
}

#[test]
fn a_total_over_the_environment_bound_is_refused() {
    let expected = digest_of(b"oversized");
    let total = (MAX_ENVIRONMENT_ENCODED_BYTES + 1) as u32;
    let frame = chunk_frame(&BlobChunk {
        offset: 0,
        total,
        digest: expected.clone(),
        bytes: vec![0; CHUNK_BYTES],
    });
    assert_refused(transfer(vec![frame], &expected, LONG, Pace::default()));
}

#[test]
fn a_frame_that_is_not_a_chunk_is_refused() {
    let values = small();
    let mut frames = frames_of(&values);
    frames[0][4] = 3;
    assert_refused(transfer(
        frames,
        &digest_for(&values),
        LONG,
        Pace::default(),
    ));
}

#[test]
fn complete_bytes_that_do_not_decode_are_refused() {
    let mut oversize_count = b"HFTE\x01".to_vec();
    oversize_count.extend_from_slice(&4097_u64.to_be_bytes());
    let mut empty_key = b"HFTE\x01".to_vec();
    empty_key.extend_from_slice(&1_u64.to_be_bytes());
    empty_key.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1, b'v']);
    for bytes in [oversize_count, empty_key] {
        let expected = digest_of(&bytes);
        assert_refused(transfer(
            raw_frames(&bytes, &expected),
            &expected,
            LONG,
            Pace::default(),
        ));
    }
}

#[test]
fn a_stalled_sender_hits_the_frame_deadline() {
    let values = small();
    let (sender, mut receiver) = channel_pair();
    let first = frames_of(&values).into_iter().take(1).collect();
    let handle = send(
        sender,
        first,
        Pace::default(),
        Arc::new(AtomicBool::new(false)),
    );
    let start = Instant::now();
    let result = receive_environment(
        &mut receiver,
        &digest_for(&values),
        Instant::now() + Duration::from_secs(5),
    );
    assert!(matches!(result, Err(Error::Poisoned)), "{result:?}");
    // Only a generous bound against a hang; the outcome is the timeout itself.
    assert!(start.elapsed() < Duration::from_secs(30));
    drop(handle.join().unwrap());
}

#[test]
fn a_slow_drip_within_each_frame_deadline_hits_the_overall_deadline() {
    let values = many();
    let frames = frames_of(&values);
    assert!(frames.len() >= 5, "{}", frames.len());
    // Four frames arrive 100 ms apart, each well inside its frame deadline; the rest are held
    // back until the receiver has finished.
    let pace = Pace {
        gap: Duration::from_millis(100),
        hold_after: Some(4),
        ..Pace::default()
    };
    let start = Instant::now();
    let result = transfer(
        frames,
        &digest_for(&values),
        Duration::from_millis(600),
        pace,
    );
    assert!(matches!(result, Err(Error::Poisoned)), "{result:?}");
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(500) && elapsed < Duration::from_secs(5),
        "{elapsed:?}"
    );
}

#[test]
fn the_same_drip_completes_when_the_overall_deadline_allows_it() {
    let values = small();
    let pace = Pace {
        gap: Duration::from_millis(150),
        ..Pace::default()
    };
    let got = transfer(
        frames_of(&values),
        &digest_for(&values),
        Duration::from_secs(5),
        pace,
    );
    assert_eq!(got.unwrap(), values);
}

#[test]
fn the_overall_deadline_starts_at_the_first_frame() {
    let values = small();
    let pace = Pace {
        initial: Duration::from_millis(1_500),
        ..Pace::default()
    };
    let got = transfer(
        frames_of(&values),
        &digest_for(&values),
        Duration::from_secs(1),
        pace,
    );
    assert_eq!(got.unwrap(), values);
}
