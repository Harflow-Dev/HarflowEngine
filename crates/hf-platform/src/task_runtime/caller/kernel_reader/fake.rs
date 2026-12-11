//! Scripted kernel platform shared by the kernel-reader unit tests.
use super::*;

pub(super) const SELF_PID: u32 = 900;
pub(super) const SELF_PPID: u32 = 800;
pub(super) const SELF_EUID: u32 = 501;
pub(super) const START: (u64, u64) = (1234, 5678);
pub(super) const TARGET_PID: u32 = 42;

/// Field values of one scripted 648-byte record.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rec {
    pub pid: i32,
    pub parent: i32,
    pub uid: u32,
    pub status: i8,
    pub seconds: i64,
    pub micros: i32,
}
impl Rec {
    pub(super) fn new(pid: i32, parent: i32, uid: u32) -> Self {
        Self {
            pid,
            parent,
            uid,
            status: 2,
            seconds: START.0 as i64,
            micros: START.1 as i32,
        }
    }
    pub(super) fn bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0xa5; RECORD_LEN];
        bytes[0..8].copy_from_slice(&self.seconds.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.micros.to_le_bytes());
        bytes[36] = self.status.to_le_bytes()[0];
        bytes[40..44].copy_from_slice(&self.pid.to_le_bytes());
        bytes[420..424].copy_from_slice(&self.uid.to_le_bytes());
        bytes[560..564].copy_from_slice(&self.parent.to_le_bytes());
        bytes
    }
}

/// `Ok(length)` is the length the read reports; `Err(errno)` fails the read.
pub(super) type ReadResult = Result<usize, i32>;

pub(super) struct Fake {
    pub strings: io::Result<(String, String)>,
    /// Result for reads of the target (any pid other than self and init).
    pub target: ReadResult,
    /// Native pid the target record claims instead of the requested one.
    pub claimed_pid: Option<i32>,
    pub self_rec: Rec,
    pub init_rec: Rec,
    pub self_read: ReadResult,
    pub init_read: ReadResult,
    pub ids: (u32, u32, u32),
    /// Value of the second `own_ids` call; the first call returns `ids`.
    pub ids_after: Option<(u32, u32, u32)>,
    pub start: Option<(u64, u64)>,
    pub reads: Vec<u32>,
    pub os_calls: usize,
    ids_calls: usize,
}
impl Fake {
    pub(super) fn new() -> Self {
        Self {
            strings: Ok(("27.2.0".into(), "26B131".into())),
            target: Ok(RECORD_LEN),
            claimed_pid: None,
            self_rec: Rec::new(SELF_PID as i32, SELF_PPID as i32, SELF_EUID),
            init_rec: Rec::new(1, 0, 0),
            self_read: Ok(RECORD_LEN),
            init_read: Ok(RECORD_LEN),
            ids: (SELF_PID, SELF_PPID, SELF_EUID),
            ids_after: None,
            start: Some(START),
            reads: Vec::new(),
            os_calls: 0,
            ids_calls: 0,
        }
    }
    /// Fake whose target read returns `result`.
    pub(super) fn with_target(result: ReadResult) -> Self {
        Self {
            target: result,
            ..Self::new()
        }
    }
}
impl KernelPlatform for Fake {
    fn os_strings(&mut self) -> io::Result<(String, String)> {
        self.os_calls += 1;
        match &self.strings {
            Ok(pair) => Ok(pair.clone()),
            Err(_) => Err(io::Error::from_raw_os_error(1)),
        }
    }
    fn read(&mut self, pid: u32, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.push(pid);
        let (result, record) = if pid == self.ids.0 {
            (self.self_read, self.self_rec)
        } else if pid == 1 {
            (self.init_read, self.init_rec)
        } else {
            let native = self.claimed_pid.unwrap_or(pid as i32);
            (self.target, Rec::new(native, 1, 501))
        };
        let length = result.map_err(io::Error::from_raw_os_error)?;
        buf[..RECORD_LEN].copy_from_slice(&record.bytes());
        Ok(length)
    }
    fn own_ids(&mut self) -> (u32, u32, u32) {
        self.ids_calls += 1;
        match (self.ids_calls, self.ids_after) {
            (n, Some(after)) if n > 1 => after,
            _ => self.ids,
        }
    }
    fn own_start(&mut self) -> io::Result<(u64, u64)> {
        self.start.ok_or_else(|| io::Error::from_raw_os_error(1))
    }
}
