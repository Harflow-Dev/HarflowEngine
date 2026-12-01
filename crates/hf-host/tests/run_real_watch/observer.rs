//! Owned bounded metadata observers; output is spooled so no pipe can deadlock.
use super::Budget;
use crate::support::Scratch;
use std::{
    fs,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
const LIMIT: u64 = 128 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn ps(scratch: &Scratch, args: &[&str], end: Instant, budget: &Budget) -> String {
    let (status, stdout, stderr) = run(scratch, "/bin/ps", args, end, budget);
    assert!(status.success(), "ps failed: {status:?}: {stderr}");
    stdout
}
pub fn lsof(scratch: &Scratch, pid: u32, database: &Path, end: Instant, budget: &Budget) -> String {
    let pid = pid.to_string();
    let path = database.to_str().unwrap();
    let (status, stdout, stderr) = run(
        scratch,
        "/usr/sbin/lsof",
        &["-nP", "-a", "-p", &pid, "-Fn", "--", path],
        end,
        budget,
    );
    assert!(
        status.success() || (status.code() == Some(1) && stderr.is_empty()),
        "lsof failed: {status:?}: {stderr}"
    );
    stdout
}
fn run(
    scratch: &Scratch,
    program: &str,
    args: &[&str],
    end: Instant,
    budget: &Budget,
) -> (ExitStatus, String, String) {
    budget.check();
    assert!(
        Instant::now() < end,
        "C5 observer deadline expired before {program}"
    );
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let out = scratch.dir.join(format!("observer-{id}.out"));
    let err = scratch.dir.join(format!("observer-{id}.err"));
    let mut child = Observer(
        Command::new(program)
            .args(args)
            .env_clear()
            .env("HOME", &scratch.dir)
            .env("TMPDIR", &scratch.dir)
            .current_dir(&scratch.dir)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap(),
    );
    while child.0.try_wait().unwrap().is_none() {
        budget.wait(end, program, Duration::from_millis(5));
    }
    let status = child.0.wait().unwrap();
    budget.check();
    let read = |path: &Path| {
        assert!(
            fs::metadata(path).unwrap().len() <= LIMIT,
            "oversized observer capture: {path:?}"
        );
        fs::read_to_string(path).unwrap()
    };
    (status, read(&out), read(&err))
}
struct Observer(Child);
impl Drop for Observer {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
