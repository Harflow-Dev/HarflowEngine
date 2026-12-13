//! Caller authority and writable store access of workflow definition mutations.
//!
//! Authority is the one `cancel` applies: worker markers refuse, the caller must be confirmed
//! (an ancestry of at least two links that is observed again before the write), and no
//! ancestry link may be a recorded task. Nothing is created before authority is decided; an
//! absent or empty root holds no recorded task.
use super::{
    caller_evidence, control_authority as authority, control_store,
    dispatch_failure::{Stage, kind},
    root_open::{OpenFailure, RootOpen, Step, classify_root_for, open_root},
    store_options,
};
use hf_application::ctl::{
    state_inspect::RootClass,
    task_control::ControlFailure,
    task_reads::{ReadError, StoreFailure},
};
use hf_domain::ctl::state_root::StateRoot;
use hf_platform::task_runtime::caller::CallerObservation;
use hf_storage::{Limits, ReadSession, RootHold, Store};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    time::{Duration, Instant},
};

/// How long one workflow mutation may take, root open included.
const BUDGET: Duration = Duration::from_secs(15);

/// A caller admitted to mutate workflow definitions under one root.
pub struct Authorized {
    root: StateRoot,
    deadline: Instant,
    caller: CallerObservation,
    class: RootClass,
    hold: RefCell<Option<RootHold>>,
    /// An open that may not create found the root gone or empty.
    vanished: Cell<bool>,
}

impl From<OpenFailure> for ControlFailure {
    fn from(failure: OpenFailure) -> Self {
        let busy = || ControlFailure::Read(ReadError::Store(StoreFailure::Busy));
        match failure {
            OpenFailure::Refused => authority::unconfirmed(),
            OpenFailure::NotPrivate { path, .. } => ControlFailure::Refused(format!(
                "State root {} must be an existing, non-symlinked directory at its canonical \
                 path, owned by the current user, with no group or other permissions. No \
                 workflow definition was changed.",
                path.display()
            )),
            OpenFailure::State(inspection) => ReadError::State(inspection).into(),
            OpenFailure::Storage {
                error: hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded,
                ..
            } => busy(),
            OpenFailure::Storage { path, error, stage } => {
                let action = match stage {
                    Stage::Open | Stage::Verify => "opened",
                    Stage::Initialize => "initialized",
                };
                ControlFailure::Refused(format!(
                    "State root {} could not be {action} as a Harflow store ({}). No workflow \
                     definition was changed.",
                    path.display(),
                    kind(&error)
                ))
            }
            OpenFailure::OutOfTime => busy(),
        }
    }
}

/// Decides authority for a mutation under `root`; creates nothing.
pub fn authorize(root: &StateRoot) -> Result<Authorized, ControlFailure> {
    let deadline = Instant::now() + BUDGET;
    if let Some(message) = authority::marker_refusal() {
        return Err(ControlFailure::Refused(message));
    }
    let caller = caller_evidence::current(deadline).map_err(authority::observation_failure)?;
    if caller.chain.len() < 2 {
        return Err(authority::unconfirmed());
    }
    let authorized = Authorized {
        root: root.clone(),
        deadline,
        caller,
        class: classify_root_for(root),
        hold: RefCell::new(None),
        vanished: Cell::new(false),
    };
    match &authorized.class {
        RootClass::Absent | RootClass::Empty => {}
        RootClass::Refused(state) => return Err(ReadError::State(state.clone()).into()),
        RootClass::MarkedStore => authorized.check_ancestry()?,
    }
    Ok(authorized)
}

impl Authorized {
    /// Whether the root already holds a store.
    pub fn has_store(&self) -> bool {
        self.class == RootClass::MarkedStore
    }

    /// No ancestry link of the caller may be a recorded task.
    fn check_ancestry(&self) -> Result<(), ControlFailure> {
        let hold = RootHold::open(
            self.root.as_str(),
            self.deadline,
            hf_platform::lease::shared(),
        )
        .map_err(control_store::failure)?;
        let read = ReadSession::open(
            self.root.as_str(),
            Limits::default(),
            self.deadline,
            hf_platform::lease::shared(),
        )
        .map_err(control_store::failure)?;
        if read.identity() != hold.identity() {
            return Err(control_store::failure(hf_storage::Error::Replaced));
        }
        let mut result = Ok(());
        read.snapshot(self.deadline, |snapshot| {
            let denied = snapshot.mutation_candidates(
                &hf_interfaces::task_runtime::LaunchValidator {
                    digest: &hf_storage::Sha256Digest,
                },
                64,
            )?;
            if self
                .caller
                .chain
                .iter()
                .any(|link| denied.contains(&link.identity))
            {
                result = Err(authority::agent());
            } else if !self.unchanged() {
                result = Err(authority::unconfirmed());
            }
            Ok(())
        })
        .map_err(|error| match error {
            // A busy or late store is a retryable refusal, not a failed inventory.
            hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded => {
                control_store::failure(error)
            }
            other => authority::inventory_failure(other),
        })?;
        hold.revalidate().map_err(control_store::failure)?;
        *self.hold.borrow_mut() = Some(hold);
        result
    }

    fn unchanged(&self) -> bool {
        caller_evidence::current(self.deadline).ok().as_ref() == Some(&self.caller)
    }

    /// The markers and the caller are checked again; call before a write.
    pub fn confirm(&self) -> Result<(), ControlFailure> {
        if Instant::now() >= self.deadline {
            return Err(control_store::failure(hf_storage::Error::DeadlineExceeded));
        }
        if let Some(message) = authority::marker_refusal() {
            return Err(ControlFailure::Refused(message));
        }
        if self.unchanged() {
            Ok(())
        } else {
            Err(authority::unconfirmed())
        }
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Opens the marked store; a store that appeared after authority was decided is
    /// inventoried against the caller first.
    fn open_marked(&self, path: &Path) -> Result<Step, ControlFailure> {
        if self.hold.borrow().is_none() {
            self.check_ancestry()?;
        }
        let opened = Store::open_with(
            path,
            Limits::default(),
            self.deadline,
            hf_platform::lease::shared(),
            store_options::validation(self.deadline),
        );
        match opened {
            Ok(store) => {
                let replaced = self
                    .hold
                    .borrow()
                    .as_ref()
                    .is_some_and(|hold| store.identity() != hold.identity());
                if replaced {
                    return Err(control_store::failure(hf_storage::Error::Replaced));
                }
                Ok(Step::Done(Box::new(store)))
            }
            Err(hf_storage::Error::Busy) => Ok(Step::Again),
            Err(error) => Err(OpenFailure::Storage {
                path: path.to_path_buf(),
                error,
                stage: Stage::Open,
            }
            .into()),
        }
    }

    fn open(&self, create: bool) -> Result<Store, ControlFailure> {
        if create {
            // Caller evidence is confirmed immediately before anything can be created.
            self.confirm()?;
        }
        open_root(&RootOpen {
            root: &self.root,
            deadline: self.deadline,
            cutoff: self.deadline,
            // Both creating paths ask first, so a refusal here creates nothing.
            reobserve: &|| {
                if !create {
                    self.vanished.set(true);
                }
                create && self.unchanged()
            },
            marked: &|path| self.open_marked(path),
        })
    }

    /// Opens the root's store, creating or initializing the root when it holds none.
    pub fn open_or_create(&self) -> Result<Store, ControlFailure> {
        self.open(true)
    }

    /// Opens the store of an existing root, creating nothing; an absent or empty root has
    /// none.
    pub fn open_existing(&self) -> Result<Option<Store>, ControlFailure> {
        if !self.has_store() {
            return Ok(None);
        }
        match self.open(false) {
            Ok(store) => Ok(Some(store)),
            // The root vanished or was emptied: there is no store to delete from.
            Err(_) if self.vanished.get() => Ok(None),
            Err(error) => Err(error),
        }
    }
}
