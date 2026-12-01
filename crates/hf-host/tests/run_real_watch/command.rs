use super::Budget;
use crate::support::Scratch;
use hf_domain::workflow::json::Json;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const LIMIT: u64 = 128 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);
#[derive(Debug)]
pub struct Reply {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
    pub began: Instant,
    pub ended: Instant,
}
impl Reply {
    pub fn json(&self) -> Json {
        hf_interfaces::workflow::json_text::parse(&self.out).unwrap()
    }
    pub fn elapsed(&self) -> Duration {
        self.ended.duration_since(self.began)
    }
}
pub struct Capture {
    child: Child,
    out: PathBuf,
    err: PathBuf,
    began: Instant,
}
impl Capture {
    pub fn spawn<S: AsRef<str>>(
        scratch: &Scratch,
        steps: &str,
        args: &[S],
        env: &[(&str, &str)],
    ) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let out = scratch.dir.join(format!("capture-{id}.out"));
        let err = scratch.dir.join(format!("capture-{id}.err"));
        let began = Instant::now();
        let child = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
            .args(args.iter().map(AsRef::as_ref))
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", scratch.bin.display()))
            .env("HOME", &scratch.dir)
            .env("TMPDIR", &scratch.dir)
            .env("HARFLOW_STATE_ROOT", &scratch.root)
            .env("FAKE_STEPS", steps)
            .env("FAKE_VERSION", "2.1.322")
            .env("FAKE_GATES", &scratch.gates)
            .env("FAKE_LOG", scratch.dir.join("starts.log"))
            .env("FAKE_PIDFILE", scratch.dir.join("desc.pid"))
            .env("FAKE_OUTLOG", scratch.dir.join("stdout.log"))
            .env("FAKE_ERRLOG", scratch.dir.join("stderr.log"))
            .envs(env.iter().copied())
            .current_dir(&scratch.dir)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap();
        Self {
            child,
            out,
            err,
            began,
        }
    }
    pub fn deadline(&self, budget: &Budget, span: Duration) -> Instant {
        (self.began + span).min(budget.end(span))
    }
    pub fn within(self, budget: &Budget, span: Duration) -> Reply {
        let end = self.deadline(budget, span);
        self.finish(end, budget)
    }
    pub fn pending(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
    pub fn finish(mut self, end: Instant, budget: &Budget) -> Reply {
        let code = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status.code();
            }
            budget.check();
            assert!(
                Instant::now() < end,
                "direct ctl child exceeded command deadline"
            );
            budget.wait(end, "direct ctl child", Duration::from_millis(10));
        };
        self.child.wait().unwrap();
        budget.check();
        let read = |path: &PathBuf| {
            assert!(
                fs::metadata(path).unwrap().len() <= LIMIT,
                "oversized capture {path:?}"
            );
            fs::read_to_string(path).unwrap()
        };
        Reply {
            code,
            out: read(&self.out),
            err: read(&self.err),
            began: self.began,
            ended: Instant::now(),
        }
    }
    pub fn opened(&mut self, scratch: &Scratch, budget: &Budget) -> bool {
        let end = self.deadline(budget, Duration::from_secs(2));
        let database = fs::canonicalize(scratch.root.join("store.sqlite3")).unwrap();
        let mut first = None;
        while Instant::now() < end && self.pending() {
            let observed = super::observer::lsof(scratch, self.child.id(), &database, end, budget);
            let present = observed
                .lines()
                .any(|line| line.strip_prefix('n') == database.to_str());
            if present {
                let initial = *first.get_or_insert(Instant::now());
                if initial.elapsed() >= Duration::from_millis(50) && self.pending() {
                    budget.check();
                    return true;
                }
            } else {
                first = None;
            }
            budget.wait(end, "database witness", Duration::from_millis(50));
        }
        budget.check();
        assert!(
            !self.pending(),
            "watch stayed pending without database witness"
        );
        false
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
