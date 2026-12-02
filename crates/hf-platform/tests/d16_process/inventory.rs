//! Complete returned numeric ps snapshot, not historical containment evidence.
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use std::{
    collections::BTreeSet,
    io::{self, Read},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn fail() -> io::Error {
    io::Error::other("D16 inventory unavailable")
}
fn drain(reader: &mut impl Read, bytes: &mut Vec<u8>) -> io::Result<bool> {
    let mut chunk = [0; 8192];
    match reader.read(&mut chunk) {
        Ok(0) => Ok(true),
        Ok(count) => {
            if bytes.len() + count > 2 * 1024 * 1024 {
                return Err(fail());
            }
            bytes.extend_from_slice(&chunk[..count]);
            Ok(false)
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}
#[derive(Default)]
pub struct Inventory {
    pending: Option<Child>,
    poisoned: bool,
}
impl Inventory {
    pub fn pending_pid(&self) -> Option<u32> {
        self.pending.as_ref().map(Child::id)
    }
    pub fn blocked(&self) -> bool {
        self.poisoned || self.pending.is_some()
    }
    pub fn finish(&mut self) -> io::Result<()> {
        if let Some(child) = self.pending.as_mut() {
            if child.try_wait()?.is_none() {
                return Err(fail());
            }
            self.pending = None;
        }
        Ok(())
    }
    pub fn table(&mut self) -> io::Result<Vec<(u32, u32, u32)>> {
        if self.blocked() {
            return Err(fail());
        }
        self.pending = Some(
            Command::new("/bin/ps")
                .args(["-axo", "pid=,ppid=,pgid="])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        let result = self.collect();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    fn collect(&mut self) -> io::Result<Vec<(u32, u32, u32)>> {
        let child = self.pending.as_mut().ok_or_else(fail)?;
        let result = capture(child);
        if result.is_err() && child.try_wait()?.is_none() {
            // This is the helper's retained direct child, never a sampled process PID.
            child.kill()?;
            let deadline = Instant::now() + Duration::from_secs(1);
            while child.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    return Err(fail());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Only positive direct-child wait evidence permits dropping the handle.
        if child.try_wait()?.is_none() {
            return Err(fail());
        }
        self.pending = None;
        parse(&result?)
    }
}
fn capture(child: &mut std::process::Child) -> io::Result<Vec<u8>> {
    let mut stdout = child.stdout.take().ok_or_else(fail)?;
    let mut stderr = child.stderr.take().ok_or_else(fail)?;
    for fd in [&stdout as &dyn std::os::fd::AsFd, &stderr] {
        let flags = fcntl(fd.as_fd(), FcntlArg::F_GETFL).map_err(|_| fail())?;
        fcntl(
            fd.as_fd(),
            FcntlArg::F_SETFL(OFlag::from_bits_truncate(flags) | OFlag::O_NONBLOCK),
        )
        .map_err(|_| fail())?;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut out_eof, mut err_eof) = (false, false);
    loop {
        if Instant::now() >= deadline {
            return Err(fail());
        }
        if !out_eof {
            out_eof = drain(&mut stdout, &mut out)?;
        }
        if !err_eof {
            err_eof = drain(&mut stderr, &mut err)?;
        }
        if !err.is_empty() {
            return Err(fail());
        }
        if let Some(status) = child.try_wait()?
            && out_eof
            && err_eof
        {
            return if status.success() {
                Ok(out)
            } else {
                Err(fail())
            };
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn parse(bytes: &[u8]) -> io::Result<Vec<(u32, u32, u32)>> {
    if bytes.is_empty() || !bytes.ends_with(b"\n") {
        return Err(fail());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| fail())?;
    let (mut rows, mut seen) = (Vec::new(), BTreeSet::new());
    for line in text.lines() {
        let values: Result<Vec<u32>, _> = line.split_ascii_whitespace().map(str::parse).collect();
        let values = values.map_err(|_| fail())?;
        if values.len() != 3 || !seen.insert(values[0]) || rows.len() >= 32768 {
            return Err(fail());
        }
        rows.push((values[0], values[1], values[2]));
    }
    Ok(rows)
}
