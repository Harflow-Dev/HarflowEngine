pub mod command;
pub mod cursor;
pub mod discovery;
pub mod gates;
pub mod observer;
pub mod pressure;
pub mod roots;
pub mod terminal;

use crate::support::{Guard, Scratch};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

pub struct Budget(Instant);
impl Budget {
    pub fn new() -> Self {
        Self(Instant::now() + Duration::from_secs(180))
    }
    pub fn check(&self) {
        assert!(Instant::now() < self.0, "C5 overall wall budget exceeded");
    }
    pub fn wait(&self, end: Instant, what: &str, span: Duration) {
        self.check();
        assert!(Instant::now() < end, "C5 timed out waiting for {what}");
        std::thread::sleep(
            span.min(end.saturating_duration_since(Instant::now()))
                .min(self.0.saturating_duration_since(Instant::now())),
        );
        self.check();
    }
    pub fn end(&self, span: Duration) -> Instant {
        self.check();
        self.0.min(Instant::now() + span)
    }
}

pub fn scratch(name: &str) -> Scratch {
    let scratch = Scratch::new_at(name, &std::env::temp_dir());
    assert_eq!(
        scratch.dir.parent(),
        Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
    );
    assert!(
        scratch.gates.join("a").as_os_str().as_encoded_bytes().len() < 104,
        "scratch socket path too long"
    );
    fs::set_permissions(&scratch.dir, fs::Permissions::from_mode(0o700)).unwrap();
    let source = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/task_runtime/tests/fake_claude.py"
    ));
    assert_eq!(
        fs::read(source).unwrap(),
        fs::read(scratch.bin.join("claude")).unwrap()
    );
    assert_eq!(fs::canonicalize(&scratch.dir).unwrap(), scratch.dir);
    scratch
}

pub fn start(
    scratch: &Scratch,
    guard: &mut Guard<'_>,
    gate: &std::os::unix::net::UnixListener,
    steps: &str,
    budget: &Budget,
) -> String {
    let output = command::Capture::spawn(
        scratch,
        steps,
        &crate::support::run_args(scratch, "Run the scripted task."),
        &[],
    )
    .within(budget, Duration::from_secs(30));
    assert_eq!(output.code, Some(0), "{output:?}");
    let document = output.json();
    let task = cursor::field(cursor::field(&document, "result"), "task_id")
        .as_str()
        .unwrap()
        .to_owned();
    discovery::held(scratch, guard, gate, budget);
    budget.check();
    assert_eq!(guard.recorded().len(), 3);
    eprintln!(
        "C5 platform={}/{} scratch={} identities={:?}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        scratch.dir.display(),
        guard.recorded()
    );
    task
}

pub fn settle(scratch: &Scratch, guard: &mut Guard<'_>, task: &str, budget: &Budget) {
    let end = budget.end(Duration::from_secs(10));
    loop {
        let output = command::Capture::spawn(scratch, "", &["status", task, "--json"], &[])
            .finish(end, budget);
        assert_eq!(output.code, Some(0), "{output:?}");
        let document = output.json();
        let status = cursor::field(&document, "task");
        if cursor::field(status, "status").as_str() == Some("completed") {
            assert_eq!(
                cursor::field(status, "exit_code")
                    .as_int()
                    .and_then(|value| value.to_i64()),
                Some(0)
            );
            break;
        }
        assert!(Instant::now() < end, "terminal status absent");
        budget.wait(end, "terminal status", Duration::from_millis(25));
    }
    let report = guard.finish(Duration::from_secs(5));
    // Guard clears keep after accounted cleanup; any signal still invalidates C5.
    scratch.keep.set(true);
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "non-natural settlement: {report:?}"
    );
    assert_eq!(report.exited.len(), 3, "{report:?}");
    eprintln!("C5 natural settlement: {report:?}");
    budget.check();
}

/// Retains failed evidence even after Guard accounts for all fixture identities.
pub struct RetainFailure<'a>(pub &'a Scratch);
impl Drop for RetainFailure<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.keep.set(true);
        }
    }
}
