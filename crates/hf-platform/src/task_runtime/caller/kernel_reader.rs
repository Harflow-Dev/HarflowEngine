//! Kernel process-record reader for every ancestry link (owner decision 2026-12-11, option B,
//! reversing the exact build allowlist of 2026-11-18).
//!
//! libproc refuses root-owned non-init processes for an unprivileged caller, so each record
//! is read from `kern.proc.pid` through hf-sys and decoded with the SDK layout. The layout is
//! not tied to a list of OS builds. Before any target record is decoded, a structural
//! self-witness reads this process's own record and init's record from the same kernel and
//! compares them with independent values: `getpid`, `getppid` (read before and after),
//! `geteuid`, libproc's start time for this process, and the expected status and root
//! identity of init. Any mismatch refuses, and no target record is read after a failed witness
//! (when the target is this process or init, that pid was already read as witness evidence).
//! The witness result is cached per `(kern.osrelease, kern.osversion)` pair; a different pair
//! is witnessed again. There is no libproc fallback: libproc only witnesses this process's own
//! start time and never reads another record. Chain identities are compared elsewhere with libproc-derived identities,
//! so the kernel record must agree with libproc on pid, parent, effective uid and start time
//! wherever libproc can read the process; tests sample that invariant. The kernel call cannot
//! be cancelled: the caller's post-read deadline check is a cooperative bound, as for the
//! earlier reads.
use super::{CallerProcessRecord, CallerRecordLayout, decode_caller_record, unknown};
use libproc::{bsd_info::BSDInfo, proc_pid::pidinfo};
use nix::libc::{CTL_KERN, KERN_PROC, KERN_PROC_PID};
use std::{io, sync::Mutex};
use sysctl::{Ctl, Sysctl};

const RECORD_LEN: usize = 648;
const BUFFER_LEN: usize = 1024;
const STATUS_RUNNING: u32 = 2;
const LAYOUT: CallerRecordLayout = CallerRecordLayout::MacOsArm64Sdk26_5;

pub(super) trait KernelPlatform {
    fn os_strings(&mut self) -> io::Result<(String, String)>;
    fn read(&mut self, pid: u32, buf: &mut [u8]) -> io::Result<usize>;
    /// This process's `(pid, ppid, euid)`.
    fn own_ids(&mut self) -> (u32, u32, u32);
    /// This process's start `(seconds, microseconds)` from libproc.
    fn own_start(&mut self) -> io::Result<(u64, u64)>;
}

struct SystemKernel;
impl KernelPlatform for SystemKernel {
    fn os_strings(&mut self) -> io::Result<(String, String)> {
        let string = |name: &str| {
            Ctl::new(name)
                .and_then(|ctl| ctl.value_string())
                .map_err(|_| unknown())
        };
        Ok((string("kern.osrelease")?, string("kern.osversion")?))
    }
    fn read(&mut self, pid: u32, buf: &mut [u8]) -> io::Result<usize> {
        let native = i32::try_from(pid).map_err(|_| unknown())?;
        hf_sys::read_into(&[CTL_KERN, KERN_PROC, KERN_PROC_PID, native], buf)
    }
    fn own_ids(&mut self) -> (u32, u32, u32) {
        (
            nix::unistd::getpid().as_raw().unsigned_abs(),
            nix::unistd::getppid().as_raw().unsigned_abs(),
            nix::unistd::geteuid().as_raw(),
        )
    }
    fn own_start(&mut self) -> io::Result<(u64, u64)> {
        let pid = nix::unistd::getpid().as_raw();
        let info = pidinfo::<BSDInfo>(pid, 0).map_err(|_| unknown())?;
        Ok((info.pbi_start_tvsec, info.pbi_start_tvusec))
    }
}

/// The `(osrelease, osversion)` strings of the last complete witness.
pub(super) struct WitnessCache(Mutex<Option<(String, String)>>);
impl WitnessCache {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(None))
    }
    /// A poisoned mutex is a refusal, never an unwrap.
    fn holds(&self, strings: &(String, String)) -> io::Result<bool> {
        let guard = self.0.lock().map_err(|_| unknown())?;
        Ok(guard.as_ref() == Some(strings))
    }
    fn publish(&self, strings: (String, String)) -> io::Result<()> {
        *self.0.lock().map_err(|_| unknown())? = Some(strings);
        Ok(())
    }
}

static WITNESS: WitnessCache = WitnessCache::new();

fn read_decoded<P: KernelPlatform + ?Sized>(
    platform: &mut P,
    pid: u32,
) -> io::Result<CallerProcessRecord> {
    let mut buf = [0u8; BUFFER_LEN];
    let length = platform.read(pid, &mut buf).map_err(|_| unknown())?;
    if length != RECORD_LEN {
        return Err(unknown());
    }
    decode_caller_record(LAYOUT, pid, &buf[..RECORD_LEN])
}

/// Compares this process's record and init's record with independent values.
fn witness<P: KernelPlatform + ?Sized>(platform: &mut P) -> io::Result<()> {
    let before = platform.own_ids();
    let own = read_decoded(platform, before.0)?;
    let after = platform.own_ids();
    let start = platform.own_start()?;
    if before != after
        || own.parent != before.1
        || own.uid != before.2
        || own.status != STATUS_RUNNING
        || (own.start_seconds, own.start_microseconds) != start
    {
        return Err(unknown());
    }
    let init = read_decoded(platform, 1)?;
    if init.parent != 0 || init.uid != 0 || init.status != STATUS_RUNNING {
        return Err(unknown());
    }
    Ok(())
}

pub(super) fn read_record(pid: u32) -> io::Result<CallerProcessRecord> {
    read_record_with(&mut SystemKernel, &WITNESS, pid)
}

pub(super) fn read_record_with<P: KernelPlatform + ?Sized>(
    platform: &mut P,
    cache: &WitnessCache,
    pid: u32,
) -> io::Result<CallerProcessRecord> {
    read_record_for_arch(std::env::consts::ARCH, platform, cache, pid)
}

fn read_record_for_arch<P: KernelPlatform + ?Sized>(
    arch: &str,
    platform: &mut P,
    cache: &WitnessCache,
    pid: u32,
) -> io::Result<CallerProcessRecord> {
    if pid == 0 || i32::try_from(pid).is_err() || arch != "aarch64" {
        return Err(unknown());
    }
    let strings = platform.os_strings().map_err(|_| unknown())?;
    if !cache.holds(&strings)? {
        witness(platform)?;
        cache.publish(strings)?;
    }
    read_decoded(platform, pid)
}

#[cfg(test)]
mod fake;
#[cfg(test)]
mod os_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod witness_tests;

#[cfg(test)]
mod pid_trace_probe;
