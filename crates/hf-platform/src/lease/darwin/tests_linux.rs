//! Interoperability with Python's `fcntl.flock`, which HarflowMCP uses on the same lock
//! files. Linux only; `python3` is present on CI.
use super::tests::{acquire, case_guard, root};
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

/// Takes the lock, prints `acquired` and holds it until stdin closes.
const HOLD: &str = r"import fcntl,sys
f=open(sys.argv[1],'r+b')
fcntl.flock(f,(fcntl.LOCK_EX if sys.argv[2]=='ex' else fcntl.LOCK_SH)|fcntl.LOCK_NB)
print('acquired',flush=True)
sys.stdin.read()
";

/// Tries the lock without blocking and prints `ACQUIRED` or `BLOCKED`.
const PROBE: &str = r"import fcntl,sys
f=open(sys.argv[1],'r+b')
try:
    fcntl.flock(f,(fcntl.LOCK_EX if sys.argv[2]=='ex' else fcntl.LOCK_SH)|fcntl.LOCK_NB)
    print('ACQUIRED',flush=True)
except BlockingIOError:
    print('BLOCKED',flush=True)
";

/// A python child whose first output line is awaited with a bound; killed and reaped on drop.
struct Py {
    child: Child,
    lines: mpsc::Receiver<String>,
    errors: mpsc::Receiver<String>,
}

impl Py {
    fn spawn(script: &str, path: &Path, mode: &str) -> Self {
        let mut child = Command::new("python3")
            .args(["-I", "-c", script])
            .arg(path)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = child.stderr.take().unwrap();
        let (send_err, errors) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ =
                std::io::Read::read_to_string(&mut std::io::Read::take(stderr, 4096), &mut text);
            let _ = send_err.send(text);
        });
        Self {
            child,
            lines,
            errors,
        }
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(3))
            .unwrap_or_else(|error| {
                let stderr = self
                    .errors
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap_or_default();
                panic!("python child output: {error}; stderr: {stderr}")
            })
    }

    /// Holds the lock and returns once the child reports it.
    fn hold(path: &Path, mode: &str) -> Self {
        let held = Self::spawn(HOLD, path, mode);
        assert_eq!(held.line(), "acquired");
        held
    }
}

impl Drop for Py {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let end = Instant::now() + Duration::from_secs(2);
        while !matches!(self.child.try_wait(), Ok(Some(_))) {
            if Instant::now() >= end {
                if !std::thread::panicking() {
                    panic!("python child was not reaped");
                }
                eprintln!("python child was not reaped");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn probe(path: &Path, mode: &str) -> String {
    Py::spawn(PROBE, path, mode).line()
}

fn lease_file() -> (PathBuf, PathBuf) {
    let root = root();
    let path = root.join("lease");
    fs::write(&path, b"").unwrap();
    (root, path)
}

#[test]
fn shared_python_and_rust_holders_coexist() {
    let _serial = case_guard();
    let (root, path) = lease_file();
    let python = Py::hold(&path, "sh");
    let rust = acquire(&path, LeaseMode::Shared).unwrap();
    assert_eq!(probe(&path, "sh"), "ACQUIRED");
    drop((rust, python));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn python_shared_holder_excludes_a_rust_exclusive_lease_until_it_exits() {
    let _serial = case_guard();
    let (root, path) = lease_file();
    let python = Py::hold(&path, "sh");
    assert_eq!(
        acquire(&path, LeaseMode::Exclusive).err(),
        Some(LeaseError::Busy)
    );
    drop(python);
    drop(acquire(&path, LeaseMode::Exclusive).unwrap());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn python_exclusive_holder_excludes_rust_shared_and_exclusive_leases() {
    let _serial = case_guard();
    let (root, path) = lease_file();
    let python = Py::hold(&path, "ex");
    for mode in [LeaseMode::Shared, LeaseMode::Exclusive] {
        assert_eq!(acquire(&path, mode).err(), Some(LeaseError::Busy));
    }
    drop(python);
    drop(acquire(&path, LeaseMode::Shared).unwrap());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rust_exclusive_lease_excludes_python_probes_until_released() {
    let _serial = case_guard();
    let (root, path) = lease_file();
    let rust = acquire(&path, LeaseMode::Exclusive).unwrap();
    assert_eq!(probe(&path, "sh"), "BLOCKED");
    assert_eq!(probe(&path, "ex"), "BLOCKED");
    drop(rust);
    assert_eq!(probe(&path, "ex"), "ACQUIRED");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rust_shared_lease_excludes_python_exclusive_but_not_shared() {
    let _serial = case_guard();
    let (root, path) = lease_file();
    let rust = acquire(&path, LeaseMode::Shared).unwrap();
    assert_eq!(probe(&path, "ex"), "BLOCKED");
    assert_eq!(probe(&path, "sh"), "ACQUIRED");
    drop(rust);
    assert_eq!(probe(&path, "ex"), "ACQUIRED");
    let _ = fs::remove_dir_all(root);
}
