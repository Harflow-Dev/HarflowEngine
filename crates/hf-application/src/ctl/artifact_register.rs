//! `register-artifact`: one metadata-only reference, registered by the verified task that
//! made the request, for that task only.
//!
//! The order is the reference's: the generic marker gate, the note, the verified caller,
//! the path authority and the file observation, then the write, whose transaction decides
//! the caller again (`recheck`). Lineage authorizes only this registration
//! (`LINEAGE_AUTHORIZES_OWN_ARTIFACT_REGISTRATION`); it stays deny-side evidence elsewhere.
mod ancestry;
mod gate;
mod liveness;
mod resolve;

pub use ancestry::Authority;
pub use gate::{PARENT_MISSING, STALE};
pub use liveness::{DeadlineLiveness, Liveness};
pub use resolve::{ANCESTORS_MAX, Hints, Judged, Judgement, RELATED_MAX, judge, select};

use super::task_reads::{ReadError, StoreFailure};
use hf_domain::{
    ctl::{
        caller::LINEAGE_AUTHORIZES_OWN_ARTIFACT_REGISTRATION,
        history::{ArtifactItem, Observation},
        task_rows::{CallerRow, TaskRecord},
    },
    process::ProcessIdentity,
    task_read::TaskId,
};

/// The kinds the reference accepts.
pub const KINDS: [&str; 4] = ["screenshot", "log", "report", "other"];
/// Longest `note` or `path`, in UTF-8 bytes.
pub const TEXT_MAX: usize = 4096;
/// The method every registration of this path records.
pub const METHOD: &str = "verified_process_lineage";

/// One parsed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterRequest {
    pub path: String,
    pub kind: String,
    pub note: String,
}

/// Why a registration did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterFailure {
    /// `caller_undecidable`: the generic marker gate.
    Undecidable(String),
    /// `artifact_error`: everything the reference reports as a value or OS error.
    Artifact(String),
    /// A store or root refusal the transport maps like the reads do.
    Read(ReadError),
    /// The commit outcome is unknown; never replayed.
    Unknown(String),
}
impl RegisterFailure {
    pub fn artifact(message: &str) -> Self {
        Self::Artifact(message.to_owned())
    }
}
impl From<StoreFailure> for RegisterFailure {
    fn from(failure: StoreFailure) -> Self {
        Self::Read(ReadError::Store(failure))
    }
}

/// The named queries the caller decision needs, from one store snapshot.
pub trait CallerSnapshot {
    /// Unfinished tasks whose process is one of `ancestors`; at most `limit + 1` rows.
    fn related(&self, ancestors: &[u32], limit: usize) -> Result<Vec<CallerRow>, StoreFailure>;
    fn record(&self, id: &TaskId) -> Result<Option<TaskRecord>, StoreFailure>;
}

/// A file as registered: the canonical spelling and what `fstat` of the walked descriptor said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub observation: Observation,
}

/// What the write transaction decides again before it appends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub chain: Vec<ProcessIdentity>,
    pub hints: Hints,
    pub expected: Authority,
}

/// The write: the item to append and the admission it is bound to.
pub struct Entry<'a> {
    pub task: &'a TaskId,
    pub item: ArtifactItem,
    pub admission: Admission,
}

/// The registered item, new or the stored duplicate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registered {
    pub task: TaskId,
    pub item: ArtifactItem,
}

/// The action `RegisterPort::read` runs over one snapshot.
pub type ReadAction<'a> =
    dyn FnMut(&dyn CallerSnapshot, &dyn Liveness) -> Result<(), RegisterFailure> + 'a;

pub trait RegisterPort {
    /// The value of an environment variable; `None` when unset.
    fn env(&self, key: &str) -> Option<String>;
    /// The calling process and its non-init ancestors, nearest first, observed now.
    fn chain(&self) -> Result<Vec<ProcessIdentity>, RegisterFailure>;
    /// Runs `action` over one snapshot of the root's store. Returns `false`, running
    /// nothing and creating nothing, when the root holds no store.
    fn read(&self, action: &mut ReadAction<'_>) -> Result<bool, RegisterFailure>;
    /// Judges the path against the task's repository and observes the file.
    fn target(&self, repo_path: &str, spelling: &str) -> Result<Target, RegisterFailure>;
    /// A fresh artifact id and the current time as Python's `isoformat`.
    fn mint(&self) -> Result<(String, String), RegisterFailure>;
    fn append(&self, entry: &Entry<'_>) -> Result<ArtifactItem, RegisterFailure>;
}

/// What one snapshot said about the caller.
struct Reading {
    /// The nearest live related task, for the generic gate.
    loose: Option<TaskId>,
    strict: Result<Option<Authority>, RegisterFailure>,
}

fn read_caller(
    snapshot: &dyn CallerSnapshot,
    live: &dyn Liveness,
    chain: &[ProcessIdentity],
    hints: &Hints,
) -> Reading {
    match resolve::judge(snapshot, chain, live) {
        Err(failure) => Reading {
            loose: None,
            strict: Err(failure),
        },
        Ok(judged) => Reading {
            loose: judged.nearest().map(|found| found.task.clone()),
            strict: authorize(snapshot, live, &judged, hints),
        },
    }
}

fn authorize(
    snapshot: &dyn CallerSnapshot,
    live: &dyn Liveness,
    judged: &Judgement,
    hints: &Hints,
) -> Result<Option<Authority>, RegisterFailure> {
    let Some(selected) = resolve::select(judged, hints)? else {
        return Ok(None);
    };
    let record = resolve::requalify(snapshot, live, &selected)?;
    ancestry::walk(snapshot, record).map(Some)
}

/// The decision the write transaction makes again from its own view: the same chain, the
/// same winner and the same authority inputs, or a refusal.
pub fn recheck(
    snapshot: &dyn CallerSnapshot,
    live: &dyn Liveness,
    chain_now: &Result<Vec<ProcessIdentity>, RegisterFailure>,
    admission: &Admission,
) -> Result<(), RegisterFailure> {
    let changed = || RegisterFailure::artifact("Caller identity changed");
    if chain_now.as_ref().ok() != Some(&admission.chain) {
        return Err(changed());
    }
    let judged = resolve::judge(snapshot, &admission.chain, live)?;
    match authorize(snapshot, live, &judged, &admission.hints)? {
        Some(now) if now == admission.expected => Ok(()),
        _ => Err(changed()),
    }
}

fn note_text(note: &str) -> Result<(), RegisterFailure> {
    if note.len() > TEXT_MAX || note.contains('\0') {
        return Err(RegisterFailure::artifact(
            "note must be a string of at most 4096 UTF-8 bytes",
        ));
    }
    Ok(())
}

/// Python's `datetime.isoformat` of a UTC time written with six fraction digits: a zero
/// fraction is left out.
pub fn isoformat(time: &str) -> String {
    time.replace(".000000+00:00", "+00:00")
}

/// Registers `request` for the verified calling task.
pub fn register(
    port: &dyn RegisterPort,
    request: &RegisterRequest,
) -> Result<Registered, RegisterFailure> {
    let signalled = gate::signals(&|key| port.env(key)).map_err(RegisterFailure::Undecidable)?;
    // With no marker the reference checks the note before it looks at any caller.
    if !signalled {
        note_text(&request.note)?;
    }
    let hints = Hints::from_env(&|key| port.env(key));
    let chain = port.chain();
    // A root with no store has no related task: the same decision over no candidates.
    let mut reading = Reading {
        loose: None,
        strict: match &chain {
            Ok(_) => resolve::select(&Judgement::default(), &hints).map(|_| None),
            Err(failure) => Err(failure.clone()),
        },
    };
    if let Ok(chain) = &chain {
        let mut seen = None;
        let has_store = port.read(&mut |snapshot, live| {
            seen = Some(read_caller(snapshot, live, chain, &hints));
            Ok(())
        })?;
        if has_store && let Some(found) = seen {
            reading = found;
        }
    }
    if signalled {
        gate::confirm(
            reading.loose.as_ref(),
            port.env("HARFLOW_TASK_ID").as_deref(),
        )
        .map_err(RegisterFailure::Undecidable)?;
    }
    if signalled {
        note_text(&request.note)?;
    }
    if !LINEAGE_AUTHORIZES_OWN_ARTIFACT_REGISTRATION {
        return Err(RegisterFailure::artifact(
            "Artifact registration requires a verified task caller",
        ));
    }
    let chain = chain?;
    let Some(authority) = reading.strict? else {
        return Err(RegisterFailure::artifact(
            "Artifact registration requires a verified task caller",
        ));
    };
    let target = port.target(&authority.repo_path, &request.path)?;
    let (artifact_id, registered_at) = port.mint()?;
    let item = ArtifactItem {
        artifact_id,
        path: target.path,
        kind: request.kind.clone(),
        note: request.note.clone(),
        registered_at,
        method: METHOD.to_owned(),
        registered: target.observation,
        plan: None,
    };
    let entry = Entry {
        task: &authority.task,
        item,
        admission: Admission {
            chain,
            hints,
            expected: authority.clone(),
        },
    };
    let item = port.append(&entry)?;
    Ok(Registered {
        task: authority.task,
        item,
    })
}
