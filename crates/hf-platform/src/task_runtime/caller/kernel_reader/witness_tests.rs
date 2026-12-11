//! Structural self-witness cases: self-record equality, init sentinel, errors, and the cache.
use super::fake::*;
use super::*;
use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(10);

fn read_target(platform: &mut Fake, cache: &WitnessCache) -> io::Result<CallerProcessRecord> {
    read_record_with(platform, cache, TARGET_PID)
}

#[test]
fn witness_passes_and_decodes_the_target() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    let record = read_target(&mut platform, &cache).expect("witnessed record");
    assert_eq!(record.pid, TARGET_PID);
    assert_eq!(platform.reads, vec![SELF_PID, 1, TARGET_PID]);
}

type Tweak = fn(&mut Fake);

fn assert_all_refused(cases: &[(&str, Tweak)]) {
    for (name, tweak) in cases {
        let mut platform = Fake::new();
        tweak(&mut platform);
        let cache = WitnessCache::new();
        assert!(read_target(&mut platform, &cache).is_err(), "{name}");
        assert!(!platform.reads.contains(&TARGET_PID), "{name}");
        assert_eq!(cache.0.lock().unwrap().as_ref(), None, "{name}");
    }
}

#[test]
fn self_record_mismatches_are_refused() {
    assert_all_refused(&[
        ("pid", |p| p.self_rec.pid += 1),
        ("parent", |p| p.self_rec.parent += 1),
        ("euid", |p| p.self_rec.uid += 1),
        ("start seconds", |p| p.self_rec.seconds += 1),
        ("start microseconds", |p| p.self_rec.micros += 1),
        ("status in range but not running", |p| p.self_rec.status = 3),
    ]);
}

#[test]
fn init_sentinel_mismatches_are_refused() {
    assert_all_refused(&[
        ("pid", |p| p.init_rec.pid = 2),
        ("parent", |p| p.init_rec.parent = 5),
        ("uid", |p| p.init_rec.uid = 501),
        ("status", |p| p.init_rec.status = 3),
    ]);
}

#[test]
fn own_ids_changing_between_bookends_is_refused() {
    assert_all_refused(&[
        ("pid", |p| {
            p.ids_after = Some((SELF_PID + 1, SELF_PPID, SELF_EUID))
        }),
        ("ppid", |p| {
            p.ids_after = Some((SELF_PID, SELF_PPID + 1, SELF_EUID))
        }),
        ("euid", |p| {
            p.ids_after = Some((SELF_PID, SELF_PPID, SELF_EUID + 1))
        }),
    ]);
}

#[test]
fn read_and_platform_failures_are_refused() {
    assert_all_refused(&[
        ("self read errno", |p| p.self_read = Err(1)),
        ("self read empty", |p| p.self_read = Ok(0)),
        ("self read short", |p| p.self_read = Ok(RECORD_LEN - 1)),
        ("self read long", |p| p.self_read = Ok(RECORD_LEN + 1)),
        ("init read errno", |p| p.init_read = Err(1)),
        ("own_start failure", |p| p.start = None),
        ("os strings failure", |p| {
            p.strings = Err(io::Error::from_raw_os_error(1))
        }),
    ]);
}

#[test]
fn non_aarch64_arch_is_refused_before_any_read() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    let result = read_record_for_arch("x86_64", &mut platform, &cache, TARGET_PID);
    assert!(result.is_err());
    assert!(platform.reads.is_empty());
    assert_eq!(platform.os_calls, 0);
    assert_eq!(cache.0.lock().unwrap().as_ref(), None);
}

#[test]
fn target_read_failure_after_cached_success_keeps_the_cache() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    read_target(&mut platform, &cache).expect("first read");
    platform.reads.clear();
    platform.target = Err(1);
    assert!(read_target(&mut platform, &cache).is_err());
    assert_eq!(platform.reads, vec![TARGET_PID]);
    platform.reads.clear();
    platform.target = Ok(RECORD_LEN);
    read_target(&mut platform, &cache).expect("read after failure");
    assert_eq!(platform.reads, vec![TARGET_PID]);
}

#[test]
fn cache_is_reused_for_the_same_strings() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    read_target(&mut platform, &cache).expect("first read");
    read_target(&mut platform, &cache).expect("second read");
    assert_eq!(platform.reads, vec![SELF_PID, 1, TARGET_PID, TARGET_PID]);
}

#[test]
fn changed_strings_are_witnessed_again() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    read_target(&mut platform, &cache).expect("first read");
    platform.strings = Ok(("27.3.0".into(), "26C1".into()));
    read_target(&mut platform, &cache).expect("second read");
    assert_eq!(
        platform.reads,
        vec![SELF_PID, 1, TARGET_PID, SELF_PID, 1, TARGET_PID]
    );
    assert_eq!(
        cache.0.lock().unwrap().clone(),
        Some(("27.3.0".to_string(), "26C1".to_string()))
    );
}

#[test]
fn failed_witness_is_not_cached_and_a_later_witness_recovers() {
    let cache = WitnessCache::new();
    let mut platform = Fake::new();
    platform.init_rec.uid = 501;
    assert!(read_target(&mut platform, &cache).is_err());
    assert_eq!(cache.0.lock().unwrap().as_ref(), None);
    platform.init_rec.uid = 0;
    platform.reads.clear();
    read_target(&mut platform, &cache).expect("recovered");
    assert_eq!(platform.reads, vec![SELF_PID, 1, TARGET_PID]);
}

fn poison(cache: &Arc<WitnessCache>) {
    let holder = Arc::clone(cache);
    let joined = thread::spawn(move || {
        let _guard = holder.0.lock().unwrap();
        panic!("poison the witness cache");
    })
    .join();
    assert!(joined.is_err());
}

#[test]
fn poisoned_cache_is_refused() {
    let cache = Arc::new(WitnessCache::new());
    poison(&cache);
    let mut platform = Fake::new();
    assert!(read_target(&mut platform, &cache).is_err());
    assert!(platform.reads.is_empty());
}

/// Delegates to `Fake`; on the init read (after the self checks, before init validation) it
/// reports `reached` and waits for `release`, with a timeout so a regression fails.
struct Gated {
    inner: Fake,
    gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
}
impl KernelPlatform for Gated {
    fn os_strings(&mut self) -> io::Result<(String, String)> {
        self.inner.os_strings()
    }
    fn read(&mut self, pid: u32, buf: &mut [u8]) -> io::Result<usize> {
        if pid == 1
            && let Some((reached, release)) = &self.gate
        {
            reached.send(()).expect("reached");
            release.recv_timeout(WAIT).expect("gate released in time");
        }
        self.inner.read(pid, buf)
    }
    fn own_ids(&mut self) -> (u32, u32, u32) {
        self.inner.own_ids()
    }
    fn own_start(&mut self) -> io::Result<(u64, u64)> {
        self.inner.own_start()
    }
}

type Outcome = (bool, Vec<u32>);

/// Starts a read that suspends at the gate; returns the release sender and the join handle.
fn spawn_gated(
    cache: &Arc<WitnessCache>,
    inner: Fake,
) -> (
    mpsc::Receiver<()>,
    mpsc::Sender<()>,
    thread::JoinHandle<Outcome>,
) {
    let (reached_tx, reached_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let cache = Arc::clone(cache);
    let handle = thread::spawn(move || {
        let mut platform = Gated {
            inner,
            gate: Some((reached_tx, release_rx)),
        };
        let ok = read_record_with(&mut platform, &cache, TARGET_PID).is_ok();
        (ok, platform.inner.reads)
    });
    (reached_rx, release_tx, handle)
}

#[test]
fn concurrent_witnesses_never_cache_the_failing_platform() {
    let cache = Arc::new(WitnessCache::new());
    let (reached, release, good) = spawn_gated(&cache, Fake::new());
    reached.recv_timeout(WAIT).expect("good witness suspended");
    assert_eq!(cache.0.lock().unwrap().as_ref(), None);
    let mut broken = Fake::new();
    broken.strings = Ok(("99.0.0".into(), "bad".into()));
    broken.init_rec.uid = 501;
    let mut platform = Gated {
        inner: broken,
        gate: None,
    };
    assert!(read_record_with(&mut platform, &cache, TARGET_PID).is_err());
    assert!(!platform.inner.reads.contains(&TARGET_PID));
    assert_eq!(cache.0.lock().unwrap().as_ref(), None);
    release.send(()).expect("release");
    let (ok, reads) = good.join().unwrap();
    assert!(ok && reads.contains(&TARGET_PID));
    assert_eq!(
        cache.0.lock().unwrap().clone(),
        Some(("27.2.0".to_string(), "26B131".to_string()))
    );
}

#[test]
fn cache_poisoned_after_the_miss_refuses_without_a_target_read() {
    let cache = Arc::new(WitnessCache::new());
    let (reached, release, handle) = spawn_gated(&cache, Fake::new());
    reached.recv_timeout(WAIT).expect("witness suspended");
    poison(&cache);
    release.send(()).expect("release");
    let (ok, reads) = handle.join().unwrap();
    assert!(!ok);
    assert!(!reads.contains(&TARGET_PID), "{reads:?}");
}
