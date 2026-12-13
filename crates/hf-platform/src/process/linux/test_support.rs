//! Synthetic proc roots shared by the Linux module's tests.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

pub(super) const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";
pub(super) const OTHER_BOOT: &str = "11111111-2222-3333-4444-555555555555";

/// A temporary directory removed on drop.
pub(super) struct TempRoot(PathBuf);

impl TempRoot {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "hf-proc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// A proc root with a valid boot id.
    pub(super) fn with_boot() -> Self {
        let root = Self::new();
        root.set_boot(BOOT);
        root
    }

    pub(super) fn set_boot(&self, boot: &str) {
        let dir = self.0.join("sys/kernel/random");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("boot_id"), format!("{boot}\n")).unwrap();
    }

    pub(super) fn write_stat(&self, pid: u32, bytes: &[u8]) {
        let dir = self.0.join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("stat"), bytes).unwrap();
    }

    pub(super) fn add(&self, pid: u32, ppid: u32, state: char, start: u64) {
        self.write_stat(pid, &stat_line(pid, "proc", state, ppid, start));
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A realistic stat line with `starttime` as field 22 (17 fields between ppid and it).
pub(super) fn stat_line(pid: u32, comm: &str, state: char, ppid: u32, start: u64) -> Vec<u8> {
    format!(
        "{pid} ({comm}) {state} {ppid} {}{start} 100 200 0\n",
        "0 ".repeat(17)
    )
    .into_bytes()
}
