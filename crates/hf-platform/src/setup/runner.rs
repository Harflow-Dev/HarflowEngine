//! A bounded child process for status probes. The child runs in its own process group with
//! piped output that is drained on threads into capped buffers, so a flooding or hanging tool,
//! or a descendant that keeps a pipe open, can neither exhaust memory nor stall the caller.
use super::errors::{os_error_text, os_error_text_for_path};
use hf_application::setup::port::{RunOutcome, RunRequest};
use nix::{
    errno::Errno,
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{
    io::{ErrorKind, Read},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// 1 MiB per stream, and 2 s for the pipes to close once the child is gone.
pub const DEFAULT_CAP: usize = 1 << 20;
pub const DEFAULT_GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub cap: usize,
    pub grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cap: DEFAULT_CAP,
            grace: DEFAULT_GRACE,
        }
    }
}

#[derive(Default)]
struct Capture {
    data: Mutex<Vec<u8>>,
    error: Mutex<Option<String>>,
    overflow: AtomicBool,
    done: AtomicBool,
}

fn drain(mut pipe: impl Read + Send + 'static, cap: usize) -> Arc<Capture> {
    let capture = Arc::new(Capture::default());
    let shared = Arc::clone(&capture);
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            let count = match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    if let Ok(mut slot) = shared.error.lock() {
                        *slot = Some(error.to_string());
                    }
                    break;
                }
            };
            let Ok(mut data) = shared.data.lock() else {
                break;
            };
            let room = cap.saturating_sub(data.len());
            data.extend_from_slice(&chunk[..count.min(room)]);
            if count > room {
                shared.overflow.store(true, Ordering::SeqCst);
            }
        }
        shared.done.store(true, Ordering::SeqCst);
    });
    capture
}

fn wait_done(captures: &[&Arc<Capture>], grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    while !captures
        .iter()
        .all(|capture| capture.done.load(Ordering::SeqCst))
    {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL);
    }
    true
}

/// What cleanup needs of a child, so the failure paths can be exercised without a real one.
trait ChildOps {
    fn kill_group(&mut self) -> Result<(), String>;
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
}

impl ChildOps for Child {
    /// A group that is already gone is not a failure.
    fn kill_group(&mut self) -> Result<(), String> {
        let pid =
            i32::try_from(self.id()).map_err(|_| "the process id is out of range".to_owned())?;
        match killpg(Pid::from_raw(pid), Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => Ok(()),
            Err(error) => Err(format!("could not kill the process group: {error}")),
        }
    }

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        Child::try_wait(self)
    }
}

/// Polls for the child's exit for at most `grace`. `Err` is the text to report.
fn reap(child: &mut dyn ChildOps, grace: Duration) -> Result<(), String> {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Err(error) => return Err(format!("could not reap the process: {error}")),
            Ok(None) if Instant::now() >= deadline => {
                return Err("the process did not exit after it was killed".to_owned());
            }
            Ok(None) => thread::sleep(POLL),
        }
    }
}

/// Kills the group and reaps the child, always trying both; the first failure is kept.
fn settle(child: &mut dyn ChildOps, grace: Duration) -> Option<String> {
    let killed = child.kill_group().err();
    let reaped = reap(child, grace).err();
    killed.or(reaped)
}

/// Python's return code: negative for a signal.
fn exit_code(status: ExitStatus) -> Option<i32> {
    status
        .code()
        .or_else(|| status.signal().map(|signal| -signal))
}

fn snapshot(capture: &Capture) -> Vec<u8> {
    capture
        .data
        .lock()
        .map(|data| data.clone())
        .unwrap_or_default()
}

fn spawn(request: &RunRequest) -> Result<Child, String> {
    let program = request.argv.first().cloned().unwrap_or_default();
    if let Some(cwd) = &request.cwd
        && let Err(error) = std::fs::metadata(cwd)
    {
        return Err(format!(
            "could not run {program}: {}",
            os_error_text_for_path(&error, cwd)
        ));
    }
    let mut command = Command::new(&program);
    command.args(&request.argv[1..]);
    if let Some(cwd) = &request.cwd {
        command.current_dir(cwd);
    }
    command
        .stdin(if request.stdin_null {
            Stdio::null()
        } else {
            Stdio::inherit()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    command.spawn().map_err(|error| {
        format!(
            "could not run {program}: {}",
            os_error_text(&error, &program)
        )
    })
}

/// Waits for the child until `deadline`: its status, or `None` on a timeout or a wait failure
/// (with the failure's text).
fn wait_for_exit(child: &mut Child, deadline: Instant) -> (Option<ExitStatus>, Option<String>) {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), None),
            Ok(None) if Instant::now() >= deadline => return (None, None),
            Ok(None) => thread::sleep(POLL),
            Err(error) => {
                return (
                    None,
                    Some(format!("could not wait for the process: {error}")),
                );
            }
        }
    }
}

/// Runs `request` within `limits`. It returns within the timeout plus three grace periods (reaping,
/// then two waits for the pipes); nothing here blocks without a deadline.
pub fn run(request: &RunRequest, limits: Limits) -> RunOutcome {
    let mut child = match spawn(request) {
        Ok(child) => child,
        Err(launch_error) => {
            return RunOutcome {
                launch_error: Some(launch_error),
                ..RunOutcome::default()
            };
        }
    };
    let (Some(stdout_pipe), Some(stderr_pipe)) = (child.stdout.take(), child.stderr.take()) else {
        let cleanup_error = settle(&mut child, limits.grace);
        return RunOutcome {
            launch_error: Some("could not capture output".to_owned()),
            cleanup_error,
            ..RunOutcome::default()
        };
    };
    let (stdout, stderr) = (
        drain(stdout_pipe, limits.cap),
        drain(stderr_pipe, limits.cap),
    );
    let deadline = Instant::now() + Duration::from_secs(request.timeout_seconds);
    let (status, wait_failure) = wait_for_exit(&mut child, deadline);
    let mut outcome = RunOutcome {
        cleanup_error: wait_failure,
        ..RunOutcome::default()
    };
    match status {
        Some(status) => outcome.exit = exit_code(status),
        None => {
            outcome.timed_out = outcome.cleanup_error.is_none();
            let failure = settle(&mut child, limits.grace);
            outcome.cleanup_error = outcome.cleanup_error.or(failure);
        }
    }
    if !wait_done(&[&stdout, &stderr], limits.grace) {
        let failure = child.kill_group().err();
        outcome.cleanup_error = outcome.cleanup_error.or(failure);
        outcome.capture_incomplete = !wait_done(&[&stdout, &stderr], limits.grace);
    }
    outcome.overflow =
        stdout.overflow.load(Ordering::SeqCst) || stderr.overflow.load(Ordering::SeqCst);
    outcome.capture_error = [&stdout, &stderr]
        .iter()
        .find_map(|capture| capture.error.lock().ok().and_then(|slot| slot.clone()));
    outcome.stdout = snapshot(&stdout);
    outcome.stderr = snapshot(&stderr);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        kill: Result<(), String>,
        wait: Vec<std::io::Result<Option<ExitStatus>>>,
        killed: bool,
    }

    impl ChildOps for Fake {
        fn kill_group(&mut self) -> Result<(), String> {
            self.killed = true;
            self.kill.clone()
        }
        fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
            self.wait.pop().unwrap_or(Ok(None))
        }
    }

    fn fake(kill: Result<(), String>, wait: Vec<std::io::Result<Option<ExitStatus>>>) -> Fake {
        Fake {
            kill,
            wait,
            killed: false,
        }
    }

    #[test]
    fn a_failed_kill_is_still_followed_by_a_reap_and_reported() {
        let mut child = fake(
            Err("no permission".into()),
            vec![Ok(Some(ExitStatus::from_raw(0)))],
        );
        assert_eq!(
            settle(&mut child, Duration::from_millis(50)).as_deref(),
            Some("no permission")
        );
        assert!(child.killed);
    }

    #[test]
    fn a_reap_error_is_reported_and_the_kill_error_wins_when_both_fail() {
        let mut child = fake(Ok(()), vec![Err(std::io::Error::other("boom"))]);
        assert_eq!(
            settle(&mut child, Duration::from_millis(50)).as_deref(),
            Some("could not reap the process: boom")
        );
        let mut both = fake(
            Err("kill failed".into()),
            vec![Err(std::io::Error::other("boom"))],
        );
        assert_eq!(
            settle(&mut both, Duration::from_millis(50)).as_deref(),
            Some("kill failed")
        );
    }

    #[test]
    fn a_child_that_never_settles_is_reported_after_the_grace_not_waited_for() {
        let mut child = fake(Ok(()), vec![]);
        let started = Instant::now();
        let text = settle(&mut child, Duration::from_millis(60));
        assert_eq!(
            text.as_deref(),
            Some("the process did not exit after it was killed")
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn interrupted_reads_retry_and_other_read_errors_are_kept() {
        struct Flaky(Vec<std::io::Result<Vec<u8>>>);
        impl Read for Flaky {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                match self.0.pop() {
                    None => Ok(0),
                    Some(Ok(bytes)) => {
                        buffer[..bytes.len()].copy_from_slice(&bytes);
                        Ok(bytes.len())
                    }
                    Some(Err(error)) => Err(error),
                }
            }
        }
        let good = drain(
            Flaky(vec![Ok(b"ok".to_vec()), Err(ErrorKind::Interrupted.into())]),
            100,
        );
        assert!(wait_done(&[&good], Duration::from_secs(2)));
        assert_eq!(
            (snapshot(&good), good.error.lock().unwrap().clone()),
            (b"ok".to_vec(), None)
        );
        let bad = drain(
            Flaky(vec![
                Err(std::io::Error::other("pipe broke")),
                Ok(b"a".to_vec()),
            ]),
            100,
        );
        assert!(wait_done(&[&bad], Duration::from_secs(2)));
        assert_eq!(bad.error.lock().unwrap().as_deref(), Some("pipe broke"));
    }
}
