//! The classify-acquire loop of a root: opens a store, initializes an empty or missing root,
//! or refuses, before anything is recorded. Run admission (`dispatch_open`) and workflow
//! definition mutations (`workflow_mutation`) share it; each supplies its own caller
//! re-observation and its own opening of a marked store.
//!
//! Each pass classifies the root without a lease (the same `classify_root` the reads and
//! `state-inspect` use), then acts:
//!
//! * `Absent` creates the root; `Empty` initializes it in place under both exclusive
//!   leases, rechecking the classification under them. A refusal is final only there.
//! * `MarkedStore` is opened and inventoried against the caller (`dispatch_marked.rs`); a
//!   marked store without its `task_dataset` row gets the row from this run.
//! * `Refused` is final, unless the reason is one a write still in progress can explain
//!   (`unmarked_nonempty`, `invalid_marker`, `infrastructure_unavailable`). Then the root is
//!   probed (`probe_initializer`) on every pass, first or later: no `store.lock` means no
//!   initializer can be active and the refusal stands; one that is held means wait, and one
//!   that can be taken exclusively gives the final classification under it. A crashed
//!   initializer therefore ends in a prompt refusal, not `state_busy` at the cutoff. A live
//!   holder on a broken store still waits until the cutoff, by design.
//!
//! Every `Busy` is retried every `LOCK_RETRY` until the cutoff (the command deadline less
//! `LAUNCH_RESERVE`), then it is `state_busy`.
use super::dispatch_failure::Stage;
use hf_application::ctl::state_inspect::{RootClass, StorePolicy, classify_root};
use hf_application::lease::{LeaseError, LeaseMode};
use hf_domain::{
    capture::FileIdentity,
    ctl::{
        inspect::{InspectReason, StateInspection},
        state_root::StateRoot,
    },
};
use hf_interfaces::ctl::state_codec::JsonStateCodec;
use hf_platform::{ctl::state_observer::FsStateObserver, task_runtime::raw::open_private_root};
use hf_storage::{Limits, Store};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    time::Instant,
};

/// Why the root could not be opened; each caller words its own refusal.
pub(super) enum OpenFailure {
    /// The caller or root changed, or an unclassified file-system error.
    Refused,
    /// The root exists but is not a private directory of the user.
    NotPrivate {
        path: PathBuf,
        error: std::io::Error,
    },
    /// The root is not one this engine may use.
    State(StateInspection),
    Storage {
        path: PathBuf,
        error: hf_storage::Error,
        stage: Stage,
    },
    /// The root stayed unavailable until the cutoff.
    OutOfTime,
}

pub(super) struct RootOpen<'a, E> {
    pub root: &'a StateRoot,
    pub deadline: Instant,
    pub cutoff: Instant,
    /// Whether the caller still equals the admitted observation.
    pub reobserve: &'a dyn Fn() -> bool,
    /// Opens a marked store.
    pub marked: &'a dyn Fn(&Path) -> Result<Step, E>,
}

pub(super) enum Step {
    Done(Box<Store>),
    /// Classify again.
    Again,
}

/// The lease-free classification of a root.
pub(super) fn classify_root_for(root: &StateRoot) -> RootClass {
    classify(root)
}

fn classify(root: &StateRoot) -> RootClass {
    let policy = StorePolicy {
        schema_version: hf_storage::SCHEMA_VERSION,
        application_id: hf_storage::APPLICATION_ID,
    };
    classify_root(&FsStateObserver, &JsonStateCodec, policy, root)
}

/// Whether a write still in progress can explain this refusal.
fn unfinished_write(reason: InspectReason) -> bool {
    matches!(
        reason,
        InspectReason::UnmarkedNonempty
            | InspectReason::InvalidMarker
            | InspectReason::InfrastructureUnavailable
    )
}

/// An existing root must pass the private-directory predicate; its identity is returned.
fn private_identity(path: &Path) -> Result<Option<FileIdentity>, OpenFailure> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => open_private_root(path)
            .map(|root| Some(root.identity().clone()))
            .map_err(|error| OpenFailure::NotPrivate {
                path: path.to_path_buf(),
                error,
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(OpenFailure::Refused),
    }
}

/// Opens the root's store, or initializes the root, within the cutoff.
pub(super) fn open_root<E: From<OpenFailure>>(open: &RootOpen<'_, E>) -> Result<Store, E> {
    loop {
        if Instant::now() >= open.cutoff {
            return Err(OpenFailure::OutOfTime.into());
        }
        #[cfg(test)]
        super::seams::open_hit(super::seams::OpenPoint::BeforeClassify);
        match step(open)? {
            Step::Done(store) => return Ok(*store),
            Step::Again => std::thread::sleep(hf_storage::LOCK_RETRY),
        }
    }
}

fn step<E: From<OpenFailure>>(open: &RootOpen<'_, E>) -> Result<Step, E> {
    let path = Path::new(open.root.as_str());
    let identity = private_identity(path)?;
    match (classify(open.root), identity) {
        (RootClass::Absent, None) => create_missing(open, path),
        (RootClass::Empty, Some(identity)) => initialize_in_place(open, path, &identity),
        (RootClass::MarkedStore, Some(_)) => (open.marked)(path),
        (RootClass::Refused(inspection), _) if unfinished_write(inspection.reason) => {
            probe_initializer(open, path, inspection)
        }
        (RootClass::Refused(inspection), _) => Err(OpenFailure::State(inspection).into()),
        // The root changed between the two observations.
        _ => Ok(Step::Again),
    }
}

/// A first look that finds a root a write in progress could explain. A Rust initializer takes
/// `store.lock` before it writes any file, so with no `store.lock` none can be active and the
/// refusal stands (nothing is created). With one, it is tried exclusively without creating
/// it: `Busy` means an initializer may be at work (wait, like any `Busy`); otherwise the root
/// is classified again under the lease and only that refusal is final.
fn probe_initializer<E: From<OpenFailure>>(
    open: &RootOpen<'_, E>,
    path: &Path,
    inspection: StateInspection,
) -> Result<Step, E> {
    let lock = path.join("store.lock");
    if !std::fs::symlink_metadata(&lock).is_ok_and(|metadata| metadata.is_file()) {
        return Err(OpenFailure::State(inspection).into());
    }
    match hf_platform::lease::shared().acquire(&lock, LeaseMode::Exclusive, false, open.deadline) {
        Err(LeaseError::Busy) => Ok(Step::Again),
        Err(_) => Err(OpenFailure::State(inspection).into()),
        Ok(guard) => {
            let class = classify(open.root);
            drop(guard);
            match class {
                RootClass::Refused(inspection) => Err(OpenFailure::State(inspection).into()),
                _ => Ok(Step::Again),
            }
        }
    }
}

/// A missing root has no recorded participants, so the caller is observed once more and
/// only then is the root created; a refusal creates nothing.
fn create_missing<E: From<OpenFailure>>(open: &RootOpen<'_, E>, path: &Path) -> Result<Step, E> {
    if !(open.reobserve)() {
        return Err(OpenFailure::Refused.into());
    }
    let created = Store::initialize_runtime(
        path,
        Limits::default(),
        open.cutoff,
        hf_platform::lease::shared(),
        super::store_options::suppressed(),
    );
    match created {
        Ok(store) => Ok(Step::Done(Box::new(store))),
        Err(hf_storage::Error::Busy) => Ok(Step::Again),
        // The root appeared between the classification and the create: classify again.
        Err(hf_storage::Error::InvalidRoot) if std::fs::symlink_metadata(path).is_ok() => {
            Ok(Step::Again)
        }
        Err(error) => Err(OpenFailure::Storage {
            path: path.to_path_buf(),
            error,
            stage: Stage::Initialize,
        }
        .into()),
    }
}

/// An empty root is initialized under both exclusive leases. The classification is made
/// again under them; only a refusal found there is final.
fn initialize_in_place<E: From<OpenFailure>>(
    open: &RootOpen<'_, E>,
    path: &Path,
    identity: &FileIdentity,
) -> Result<Step, E> {
    if !(open.reobserve)() {
        return Err(OpenFailure::Refused.into());
    }
    let seen = RefCell::new(None);
    let changed = std::cell::Cell::new(false);
    let outcome = Store::initialize_runtime_in_place(
        path,
        identity,
        Limits::default(),
        open.cutoff,
        hf_platform::lease::shared(),
        super::store_options::suppressed(),
        &|| {
            #[cfg(test)]
            super::seams::open_hit(super::seams::OpenPoint::UnderInitLease);
            let class = classify(open.root);
            // The caller is observed again under the lease, so a change refuses the creation.
            let empty = class == RootClass::Empty && {
                let same = (open.reobserve)();
                changed.set(!same);
                same
            };
            *seen.borrow_mut() = Some(class);
            empty
        },
    );
    match outcome {
        Ok(Some(store)) => Ok(Step::Done(Box::new(store))),
        // A caller that changed under the lease is final: no later pass may initialize.
        Ok(None) if changed.get() => Err(OpenFailure::Refused.into()),
        Ok(None) => match seen.take() {
            Some(RootClass::Refused(inspection)) => Err(OpenFailure::State(inspection).into()),
            // A store appeared, or the root vanished: the next pass opens or creates it.
            _ => Ok(Step::Again),
        },
        Err(hf_storage::Error::Busy) => Ok(Step::Again),
        Err(error) => Err(OpenFailure::Storage {
            path: path.to_path_buf(),
            error,
            stage: Stage::Initialize,
        }
        .into()),
    }
}
