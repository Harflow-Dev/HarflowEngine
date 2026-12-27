#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A scratch root with a real store, a seeded running task whose process is this test
//! process, and bounded runs of the built `harflow-ctl` as its child.
use hf_application::ctl::task_reads::ProcessViewPort;
use hf_domain::{
    ctl::{caller::PidObservation, history::ArtifactItem},
    process::ProcessIdentity,
    task_read::{Coverage, TaskId},
};
use hf_platform::process::PsProcessView;
use hf_storage::{
    FixtureArtifact, Limits, ReadSession, Store, TaskCreate, TaskFacts, TaskFixture, TaskProcess,
};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

pub const TASK: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
pub const OTHER: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
pub const MARKER_KEYS: [&str; 5] = [
    "HARFLOW_TASK_ID",
    "PB_TASK_ID",
    "HARFLOW_DEPTH",
    "PB_DEPTH",
    "HARFLOW_ROOT_TASK_ID",
];
static COUNTER: AtomicU32 = AtomicU32::new(0);
/// One scratch root at a time: the store lease is shared by the whole process.
static SERIAL: Mutex<()> = Mutex::new(());

pub struct Scratch {
    pub base: PathBuf,
    _serial: MutexGuard<'static, ()>,
}
impl Scratch {
    pub fn new(tag: &str) -> Self {
        let serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("hf-reg-{tag}-{}-{number}", std::process::id()));
        fs::create_dir_all(base.join("home")).unwrap();
        fs::create_dir_all(base.join("repo/out")).unwrap();
        fs::write(base.join("repo/out/a.txt"), b"artifact bytes").unwrap();
        Self {
            base: fs::canonicalize(&base).unwrap(),
            _serial: serial,
        }
    }
    pub fn root(&self) -> PathBuf {
        self.base.join("state")
    }
    pub fn repo(&self) -> String {
        self.base.join("repo").to_str().unwrap().into()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

pub fn identity_of(pid: u32) -> ProcessIdentity {
    match PsProcessView::system().observe(pid) {
        PidObservation::Present(identity) => identity,
        other => panic!("{other:?}"),
    }
}

pub fn task_id(text: &str) -> TaskId {
    TaskId::new(text.into()).unwrap()
}

pub fn facts(scratch: &Scratch, status: &str, exit: Option<i64>) -> TaskFacts {
    TaskFacts {
        id: task_id(TASK),
        backend: "codex".into(),
        repo_path: scratch.repo(),
        session_id: Some("session".into()),
        status: status.into(),
        exit_code: exit,
        started_at: "2026-01-10T10:00:00+00:00".into(),
        started_at_us: 1_768_039_200_000_000,
        finished_at: None,
        finished_at_us: None,
        output_drained: false,
        title: None,
        model: None,
        continuation_of: None,
        chain_root: None,
    }
}

/// A store holding one task whose process is `pid`.
pub fn seed(scratch: &Scratch, status: &str, exit: Option<i64>, pid: u32) -> Store {
    let store = Store::initialize_fixture(
        scratch.root(),
        Limits::default(),
        deadline(),
        hf_platform::lease::shared(),
    )
    .unwrap();
    let all = Coverage {
        discovery_complete: true,
        ownership_complete: true,
        source_complete: true,
    };
    let empty = TaskFixture {
        rows: Vec::new(),
        launches: Vec::new(),
        coverage: all,
    };
    store.replace_task_fixture(&empty, deadline()).unwrap();
    store
        .create_task(
            &TaskCreate {
                facts: facts(scratch, status, exit),
                header: b"{}".to_vec(),
                status: b"{}".to_vec(),
                prompt: "p".into(),
                process: Some(TaskProcess {
                    pid,
                    start: Some(identity_of(pid)),
                }),
            },
            deadline(),
        )
        .unwrap();
    store
}

/// A store whose running task is this test process, the ancestor of every ctl run.
pub fn seed_self(scratch: &Scratch) -> Store {
    seed(scratch, "running", None, std::process::id())
}

#[derive(Debug)]
pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn command(scratch: &Scratch, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"));
    command
        .args(args)
        .current_dir(&scratch.base)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", scratch.root())
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub fn run(scratch: &Scratch, args: &[&str], env: &[(&str, &str)]) -> Ran {
    let output = command(scratch, args, env).output().unwrap();
    Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// `register-artifact PATH --kind report` plus `extra` arguments.
pub fn register(scratch: &Scratch, path: &str, extra: &[&str], env: &[(&str, &str)]) -> Ran {
    let mut args = vec!["register-artifact", path, "--kind", "report"];
    args.extend_from_slice(extra);
    run(scratch, &args, env)
}

/// The stored items of the task, read straight from the store.
pub fn items(scratch: &Scratch) -> Vec<ArtifactItem> {
    let session = ReadSession::open(
        scratch.root(),
        Limits::default(),
        deadline(),
        hf_platform::lease::shared(),
    )
    .unwrap();
    session
        .snapshot(deadline(), |snapshot| {
            snapshot.artifact_items(&task_id(TASK), 0, 100)
        })
        .unwrap()
}

pub fn fixture_artifact(item: &ArtifactItem) -> FixtureArtifact {
    FixtureArtifact {
        artifact_id: item.artifact_id.clone(),
        path: item.path.clone(),
        kind: item.kind.clone(),
        note: item.note.clone(),
        registered_at: item.registered_at.clone(),
        provenance_method: item.method.clone(),
        device: item.registered.device,
        inode: item.registered.inode,
        size: item.registered.size,
        mtime_ns: u64::try_from(item.registered.mtime_ns).unwrap(),
        plan: None,
        encoded_len: 0,
    }
}

pub fn filler(n: usize) -> FixtureArtifact {
    FixtureArtifact {
        artifact_id: format!("filler-{n}"),
        path: format!("/filler/{n}"),
        kind: "report".into(),
        note: String::new(),
        registered_at: "2026-01-10T10:04:00+00:00".into(),
        provenance_method: "verified_process_lineage".into(),
        device: 1,
        inode: n as u64,
        size: 1,
        mtime_ns: 1,
        plan: None,
        encoded_len: 0,
    }
}
