use super::fake::*;
use super::*;
use crate::task_runtime::caller::{CallerEvidenceSource, observe_caller_with_source};
use std::time::{Duration, Instant};

const BOOT_A: &str = "00000000-0000-4000-8000-00000000000a";
const BOOT_B: &str = "00000000-0000-4000-8000-00000000000b";

#[test]
fn witnessed_host_decodes_init_and_non_init_records() {
    for (pid, parent, uid) in [(1u32, 0u32, 0u32), (TARGET_PID, 1, 501)] {
        let cache = WitnessCache::new();
        let mut platform = Fake::new();
        let record = read_record_with(&mut platform, &cache, pid).expect("witnessed record");
        assert_eq!(
            record,
            CallerProcessRecord {
                pid,
                parent,
                uid,
                status: 2,
                start_seconds: START.0,
                start_microseconds: START.1,
            }
        );
        assert_eq!(platform.reads, vec![SELF_PID, 1, pid]);
    }
}

#[test]
fn any_os_strings_are_accepted_once_witnessed() {
    for (release, version) in [("25.6.0", "25G83"), ("27.2.0", "26B131"), ("99.0.0", "x")] {
        let cache = WitnessCache::new();
        let mut platform = Fake::new();
        platform.strings = Ok((release.into(), version.into()));
        assert!(read_record_with(&mut platform, &cache, TARGET_PID).is_ok());
    }
}

#[test]
fn mismatched_pid_record_is_refused() {
    let mut platform = Fake::new();
    platform.claimed_pid = Some(7);
    assert!(read_record_with(&mut platform, &WitnessCache::new(), TARGET_PID).is_err());
}

#[test]
fn invalid_pids_are_refused_before_any_read() {
    for pid in [0, u32::try_from(i32::MAX).unwrap() + 1, u32::MAX] {
        let mut platform = Fake::new();
        assert!(
            read_record_with(&mut platform, &WitnessCache::new(), pid).is_err(),
            "pid {pid}"
        );
        assert!(platform.reads.is_empty());
        assert_eq!(platform.os_calls, 0);
    }
}

#[test]
fn system_reader_rejects_short_or_oversized_record() {
    for length in [0, 647, 649, 1024] {
        let mut platform = Fake::with_target(Ok(length));
        assert!(
            read_record_with(&mut platform, &WitnessCache::new(), TARGET_PID).is_err(),
            "length {length}"
        );
    }
}

#[test]
fn system_reader_refuses_errno() {
    for errno in [nix::libc::ENOMEM, nix::libc::EPERM, nix::libc::ESRCH] {
        let mut platform = Fake::with_target(Err(errno));
        assert!(
            read_record_with(&mut platform, &WitnessCache::new(), TARGET_PID).is_err(),
            "errno {errno}"
        );
    }
}

#[test]
fn unsupported_architecture_and_os_strings_failure_refuse_without_reads() {
    let mut platform = Fake::new();
    let result = read_record_for_arch("x86_64", &mut platform, &WitnessCache::new(), TARGET_PID);
    assert!(result.is_err());
    assert!(platform.reads.is_empty());
    let mut platform = Fake::new();
    platform.strings = Err(io::Error::from_raw_os_error(1));
    assert!(read_record_with(&mut platform, &WitnessCache::new(), TARGET_PID).is_err());
    assert!(platform.reads.is_empty());
}

/// Every record, init and non-init, through the fake platform with scripted boot bookends.
struct Composed {
    platform: Fake,
    cache: WitnessCache,
    boots: Vec<&'static str>,
    calls: usize,
}
impl CallerEvidenceSource for Composed {
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn boot_uuid(&mut self) -> io::Result<String> {
        let value = self.boots[self.calls.min(self.boots.len() - 1)];
        self.calls += 1;
        Ok(value.into())
    }
    fn record(&mut self, pid: u32) -> io::Result<CallerProcessRecord> {
        read_record_with(&mut self.platform, &self.cache, pid)
    }
    fn real_uid(&mut self) -> u32 {
        501
    }
}

#[test]
fn system_reader_boot_bookend_change_refuses() {
    let deadline = Instant::now() + Duration::from_secs(60);
    let observe = |boots: Vec<&'static str>| {
        let mut source = Composed {
            platform: Fake::new(),
            cache: WitnessCache::new(),
            boots,
            calls: 0,
        };
        let result = observe_caller_with_source(TARGET_PID, deadline, &mut source);
        (result, source.platform.reads)
    };
    let (result, reads) = observe(vec![BOOT_A]);
    assert!(result.is_ok());
    assert!(reads.contains(&1) && reads.contains(&TARGET_PID));
    assert!(observe(vec![BOOT_A, BOOT_B]).0.is_err());
}
