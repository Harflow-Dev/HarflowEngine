//! `register-artifact` composition: the caller decision over one store snapshot, the path
//! authority and file observation, and the append, whose transaction decides the caller
//! again from its own view. Nothing is created: a root that holds no store is refused.
use super::{artifact_register_write as write, caller_evidence, root_open::classify_root_for};
use hf_application::ctl::{
    artifact_register::{
        self, CallerSnapshot, DeadlineLiveness, Entry, ReadAction, RegisterFailure, RegisterPort,
        RegisterRequest, Registered, Target,
    },
    state_inspect::RootClass,
    task_reads::{ReadError, StoreFailure},
};
use hf_domain::{
    ctl::{
        state_root::StateRoot,
        task_rows::{CallerRow, TaskRecord},
    },
    process::ProcessIdentity,
    task_read::TaskId,
};
use hf_platform::{ctl::artifact_register::RegisterTargets, process::PsProcessView};
use hf_storage::{Limits, ReadSession, RootHold, TaskSnapshot};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

/// How long one registration may take, from the first read to the commit.
const BUDGET: Duration = Duration::from_secs(15);
/// Session candidates cannot match: Rust stores no process group.
const NO_SESSION: i64 = -1;

pub(super) fn store_failure(error: &hf_storage::Error) -> RegisterFailure {
    RegisterFailure::Read(ReadError::Store(hf_storage::store_failure(error)))
}

pub(super) struct Host<'a> {
    pub(super) root: &'a StateRoot,
    pub(super) deadline: Instant,
    targets: RegisterTargets,
    pub(super) hold: RefCell<Option<RootHold>>,
}

/// Registers one artifact reference for the verified calling task.
pub fn register_artifact(
    root: &StateRoot,
    request: &RegisterRequest,
) -> Result<Registered, RegisterFailure> {
    let host = Host {
        root,
        deadline: Instant::now() + BUDGET,
        targets: RegisterTargets::new(),
        hold: RefCell::new(None),
    };
    artifact_register::register(&host, request)
}

/// The snapshot's two queries, mapped to the use case's port.
pub(super) struct Callers<'a, 'b>(pub(super) &'a TaskSnapshot<'b>);
impl CallerSnapshot for Callers<'_, '_> {
    fn related(&self, ancestors: &[u32], limit: usize) -> Result<Vec<CallerRow>, StoreFailure> {
        self.0
            .related_callers_with_damaged(NO_SESSION, ancestors, Some(limit))
            .map_err(|error| hf_storage::store_failure(&error))
    }
    fn record(&self, id: &TaskId) -> Result<Option<TaskRecord>, StoreFailure> {
        self.0
            .record(id)
            .map_err(|error| hf_storage::store_failure(&error))
    }
}

pub(super) fn chain(deadline: Instant) -> Result<Vec<ProcessIdentity>, RegisterFailure> {
    caller_evidence::current(deadline)
        .map(|observed| {
            observed
                .chain
                .into_iter()
                .map(|link| link.identity)
                .collect()
        })
        .map_err(|_| RegisterFailure::artifact("Caller ancestry is unavailable"))
}

impl RegisterPort for Host<'_> {
    fn env(&self, key: &str) -> Option<String> {
        std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
    }

    fn chain(&self) -> Result<Vec<ProcessIdentity>, RegisterFailure> {
        chain(self.deadline)
    }

    fn read(&self, action: &mut ReadAction<'_>) -> Result<bool, RegisterFailure> {
        match classify_root_for(self.root) {
            RootClass::Absent | RootClass::Empty => return Ok(false),
            RootClass::Refused(state) => {
                return Err(RegisterFailure::Read(ReadError::State(state)));
            }
            RootClass::MarkedStore => {}
        }
        let shared = hf_platform::lease::shared();
        let hold = RootHold::open(self.root.as_str(), self.deadline, shared)
            .map_err(|error| store_failure(&error))?;
        let session = ReadSession::open(
            self.root.as_str(),
            Limits::default(),
            self.deadline,
            hf_platform::lease::shared(),
        )
        .map_err(|error| store_failure(&error))?;
        if session.identity() != hold.identity() {
            return Err(store_failure(&hf_storage::Error::Replaced));
        }
        let system = PsProcessView::system();
        let live = DeadlineLiveness::new(&system, self.deadline);
        let mut result = Ok(());
        session
            .snapshot(self.deadline, |snapshot| {
                result = action(&Callers(snapshot), &live);
                Ok(())
            })
            .map_err(|error| store_failure(&error))?;
        hold.revalidate().map_err(|error| store_failure(&error))?;
        *self.hold.borrow_mut() = Some(hold);
        result.map(|()| true)
    }

    fn target(&self, repo_path: &str, spelling: &str) -> Result<Target, RegisterFailure> {
        self.targets
            .observe(repo_path, spelling)
            .map_err(RegisterFailure::Artifact)
    }

    fn mint(&self) -> Result<(String, String), RegisterFailure> {
        let id = hf_platform::ctl::artifact_register::artifact_id()
            .ok_or_else(|| RegisterFailure::artifact("Artifact identity cannot be established."))?;
        let at = super::timestamp()
            .map_err(|_| RegisterFailure::artifact("Current time cannot be established."))?;
        Ok((id, artifact_register::isoformat(&at)))
    }

    fn append(
        &self,
        entry: &Entry<'_>,
    ) -> Result<hf_domain::ctl::history::ArtifactItem, RegisterFailure> {
        write::append(self, entry)
    }
}
