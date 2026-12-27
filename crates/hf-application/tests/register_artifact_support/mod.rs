#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A scripted world behind the `register-artifact` ports: a process chain, related rows,
//! task records, per-pid liveness verdicts and a log of every effect.
use hf_application::ctl::{
    artifact_register::{
        Admission, CallerSnapshot, Entry, Liveness, ReadAction, RegisterFailure, RegisterPort,
        RegisterRequest, Target, recheck,
    },
    task_reads::StoreFailure,
};
use hf_domain::{
    ctl::{
        caller::IdentityVerdict,
        history::{ArtifactItem, Observation},
        task_rows::{CallerRow, ChainRoot, ProcessRecord, TaskFacts, TaskRecord},
    },
    process::ProcessIdentity,
    task_read::TaskId,
};
use std::{cell::RefCell, collections::HashMap};

pub const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";
/// The registering process.
pub const OWN: u32 = 900;
/// The wrapper process that is the task's agent.
pub const WRAPPER: u32 = 10;
pub const OUTER: u32 = 5;
pub const NOTE_MESSAGE: &str = "note must be a string of at most 4096 UTF-8 bytes";

pub fn id(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(pid, 1_000 + u64::from(pid), 5, BOOT.to_string()).unwrap()
}

pub fn task(n: u32) -> TaskId {
    TaskId::new(format!("{n:08x}-0000-4000-8000-000000000000")).unwrap()
}

pub fn row(n: u32, pid: u32) -> CallerRow {
    CallerRow {
        task: task(n),
        status: "running".into(),
        exit_code: None,
        process: ProcessRecord {
            pid,
            start: Some(id(pid)),
        },
    }
}

pub fn facts(n: u32, parent: Option<u32>) -> TaskFacts {
    TaskFacts {
        id: task(n),
        backend: "codex".into(),
        repo_path: "/repo".into(),
        session_id: Some("s".into()),
        status: "running".into(),
        exit_code: None,
        started_at: "2026-01-01T00:00:00+00:00".into(),
        started_at_us: 1,
        finished_at: None,
        finished_at_us: None,
        output_drained: false,
        title: None,
        model: None,
        continuation_of: parent.map(task),
        chain_root: ChainRoot::Absent,
    }
}

pub fn record(n: u32, pid: u32, parent: Option<u32>) -> TaskRecord {
    TaskRecord {
        facts: facts(n, parent),
        header: b"{}".to_vec(),
        status_blob: None,
        process: Some(ProcessRecord {
            pid,
            start: Some(id(pid)),
        }),
        owner: None,
    }
}

pub fn failure(message: &str) -> RegisterFailure {
    RegisterFailure::artifact(message)
}

pub fn request() -> RegisterRequest {
    RegisterRequest {
        path: "out.txt".into(),
        kind: "report".into(),
        note: "n".into(),
    }
}

/// One store snapshot: `related` serves its rows as given (capped at `limit + 1`).
#[derive(Clone, Default)]
pub struct Snap {
    pub rows: Vec<CallerRow>,
    pub records: HashMap<String, TaskRecord>,
    pub asked: RefCell<Vec<Vec<u32>>>,
}
impl Snap {
    pub fn with_record(mut self, record: TaskRecord) -> Self {
        self.records
            .insert(record.facts.id.as_str().to_owned(), record);
        self
    }
}
impl CallerSnapshot for Snap {
    fn related(&self, ancestors: &[u32], limit: usize) -> Result<Vec<CallerRow>, StoreFailure> {
        self.asked.borrow_mut().push(ancestors.to_vec());
        Ok(self.rows.iter().take(limit + 1).cloned().collect())
    }
    fn record(&self, id: &TaskId) -> Result<Option<TaskRecord>, StoreFailure> {
        Ok(self.records.get(id.as_str()).cloned())
    }
}

/// Verdicts by pid; any other pid is `fallback`.
#[derive(Clone)]
pub struct Live {
    pub verdicts: HashMap<u32, IdentityVerdict>,
    pub fallback: IdentityVerdict,
}
impl Live {
    pub fn alive() -> Self {
        Self {
            verdicts: HashMap::new(),
            fallback: IdentityVerdict::Alive,
        }
    }
    pub fn with(mut self, pid: u32, verdict: IdentityVerdict) -> Self {
        self.verdicts.insert(pid, verdict);
        self
    }
}
impl Liveness for Live {
    fn verdict(&self, process: &ProcessRecord) -> IdentityVerdict {
        self.verdicts
            .get(&process.pid)
            .copied()
            .unwrap_or(self.fallback)
    }
}

pub fn chain() -> Vec<ProcessIdentity> {
    vec![id(OWN), id(WRAPPER), id(OUTER)]
}

pub fn observation() -> Observation {
    Observation {
        device: 1,
        inode: 2,
        size: 3,
        mtime_ns: -4,
    }
}

/// The standard world: task 1 runs as the wrapper, the caller is its child.
pub fn standard_snap() -> Snap {
    Snap {
        rows: vec![row(1, WRAPPER)],
        ..Snap::default()
    }
    .with_record(record(1, WRAPPER, None))
}

type Appended = (TaskId, ArtifactItem, Admission);

pub struct Port {
    pub env: HashMap<String, String>,
    pub chain: Result<Vec<ProcessIdentity>, RegisterFailure>,
    /// `None`: the root holds no store.
    pub store: Option<(Snap, Live)>,
    pub target: Result<Target, RegisterFailure>,
    /// What `append` answers instead of echoing the item.
    pub append_answer: Option<Result<ArtifactItem, RegisterFailure>>,
    /// What `mint` answers instead of the fixed id and time.
    pub minted: Option<(String, String)>,
    /// The view the write transaction re-decides from: snapshot, liveness, chain now.
    pub admission: Option<(Snap, Live, Result<Vec<ProcessIdentity>, RegisterFailure>)>,
    pub log: RefCell<Vec<String>>,
    pub appended: RefCell<Vec<Appended>>,
}

pub fn port() -> Port {
    Port {
        env: HashMap::new(),
        chain: Ok(chain()),
        store: Some((standard_snap(), Live::alive())),
        target: Ok(Target {
            path: "/repo/out.txt".into(),
            observation: observation(),
        }),
        append_answer: None,
        minted: None,
        admission: None,
        log: RefCell::new(Vec::new()),
        appended: RefCell::new(Vec::new()),
    }
}

impl Port {
    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }
    pub fn snap(&mut self) -> &mut Snap {
        &mut self.store.as_mut().unwrap().0
    }
    pub fn calls(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

impl RegisterPort for Port {
    fn env(&self, key: &str) -> Option<String> {
        self.env.get(key).cloned()
    }
    fn chain(&self) -> Result<Vec<ProcessIdentity>, RegisterFailure> {
        self.chain.clone()
    }
    fn read(&self, action: &mut ReadAction<'_>) -> Result<bool, RegisterFailure> {
        self.log.borrow_mut().push("read".into());
        match &self.store {
            None => Ok(false),
            Some((snap, live)) => action(snap, live).map(|()| true),
        }
    }
    fn target(&self, repo_path: &str, spelling: &str) -> Result<Target, RegisterFailure> {
        self.log
            .borrow_mut()
            .push(format!("target {repo_path} {spelling}"));
        self.target.clone()
    }
    fn mint(&self) -> Result<(String, String), RegisterFailure> {
        self.log.borrow_mut().push("mint".into());
        Ok(self
            .minted
            .clone()
            .unwrap_or_else(|| ("art-1".into(), "2026-01-10T10:04:00+00:00".into())))
    }
    fn append(&self, entry: &Entry<'_>) -> Result<ArtifactItem, RegisterFailure> {
        self.log.borrow_mut().push("append".into());
        if let Some((snap, live, now)) = &self.admission {
            recheck(snap, live, now, &entry.admission)?;
        }
        self.appended.borrow_mut().push((
            entry.task.clone(),
            entry.item.clone(),
            entry.admission.clone(),
        ));
        self.append_answer
            .clone()
            .unwrap_or_else(|| Ok(entry.item.clone()))
    }
}
