//! Byte-oriented `/proc/<pid>/stat` parsing and the start-time encoding.
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

/// Upper bound for one stat read; a real line is a few hundred bytes.
pub(crate) const STAT_CAP: usize = 4096;

/// The fields the engine uses from one stat line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Stat {
    pub pid: u32,
    pub state: u8,
    pub ppid: u32,
    /// Start time in clock ticks (USER_HZ units) since boot.
    pub starttime: u64,
}

/// The outcome of reading one pid's stat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StatRead {
    Parsed(Stat),
    /// Unreadable or malformed; carries the OS error when there was one.
    Unreadable(Option<i32>),
}

impl StatRead {
    /// True when the entry vanished between listing and reading.
    pub(crate) fn is_gone(&self) -> bool {
        matches!(
            self,
            Self::Unreadable(Some(code))
                if *code == nix::errno::Errno::ENOENT as i32
                    || *code == nix::errno::Errno::ESRCH as i32
        )
    }
}

impl StatRead {
    /// True when the read was refused for permission (`hidepid=1` hides other users'
    /// processes this way). Malformed stat, a directory, and every other error are not.
    pub(crate) fn is_denied(&self) -> bool {
        matches!(
            self,
            Self::Unreadable(Some(code))
                if *code == nix::errno::Errno::EACCES as i32
                    || *code == nix::errno::Errno::EPERM as i32
        )
    }
}

/// Parses one stat line for `expected`. `comm` may contain spaces and parentheses, so it
/// ends at the last `)`. No UTF-8 is required.
pub(crate) fn parse_stat(bytes: &[u8], expected: u32) -> Option<Stat> {
    let open = bytes.windows(2).position(|pair| pair == b" (")?;
    let close = bytes.iter().rposition(|byte| *byte == b')')?;
    if close <= open + 1 {
        return None;
    }
    let pid: u32 = std::str::from_utf8(&bytes[..open]).ok()?.parse().ok()?;
    if pid != expected {
        return None;
    }
    let mut fields = bytes[close + 1..]
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty());
    let state = fields.next().filter(|field| field.len() == 1)?[0];
    let ppid = number(fields.next()?)?;
    // Fields 5..=21: pgrp, session, tty_nr, tpgid, flags, minflt, cminflt, majflt, cmajflt,
    // utime, stime, cutime, cstime, priority, nice, num_threads, itrealvalue.
    let starttime = number(fields.nth(17)?)?;
    Some(Stat {
        pid,
        state,
        ppid: u32::try_from(ppid).ok()?,
        starttime,
    })
}

fn number(field: &[u8]) -> Option<u64> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// Maps start ticks to the identity's (seconds, microseconds) pair.
///
/// The ticks are clock ticks since boot (USER_HZ units). The encoding deliberately ignores
/// the clock rate and is an intentional opaque, boot-relative value: later slices must not
/// "fix" it into wall-clock seconds. It is injective and never yields zero seconds.
pub(crate) fn encode_start(ticks: u64) -> (u64, u64) {
    (1 + ticks / 1_000_000, ticks % 1_000_000)
}

/// Reads at most `cap` bytes of a file; a longer file is an error.
pub(crate) fn read_bounded(path: &Path, cap: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(io::Error::other("proc file exceeds its bound"));
    }
    Ok(bytes)
}

/// Reads and parses `<root>/<pid>/stat`.
pub(crate) fn read_stat(root: &Path, pid: u32) -> StatRead {
    match read_bounded(&root.join(pid.to_string()).join("stat"), STAT_CAP) {
        Ok(bytes) => parse_stat(&bytes, pid).map_or(StatRead::Unreadable(None), StatRead::Parsed),
        Err(error) => StatRead::Unreadable(error.raw_os_error()),
    }
}

/// Reads the trimmed boot id under `<root>/sys/kernel/random/boot_id`.
pub(crate) fn read_boot(root: &Path) -> Option<String> {
    let bytes = read_bounded(&root.join("sys/kernel/random/boot_id"), 128).ok()?;
    String::from_utf8(bytes.trim_ascii().to_vec()).ok()
}
