//! The root of one run: a classify-acquire loop that opens a store, initializes an empty
//! or missing root, or refuses, before anything is recorded.
//!
//! Each pass classifies the root without a lease (the same `classify_root` the reads and
//! `state-inspect` use), then acts:
//!
//! * `Absent` creates the root; `Empty` initializes it in place under both exclusive
//!   leases, rechecking the classification under them. A refusal is final only there.
//! * `MarkedStore` is opened, its `task_dataset` row required (a marked store without one
//!   is still being initialized) and inventoried against the caller.
//! * `Refused` is returned, unless a `Busy` was seen in this invocation and the reason is
//!   one a write still in progress can explain (`unmarked_nonempty`, `invalid_marker`,
//!   `infrastructure_unavailable`): without the `store.lock` holder, a root that is
//!   mid-initialization looks like a stray one, so the pass repeats.
//!
//! Every `Busy` is retried every `LOCK_RETRY` until the cutoff (the command deadline less
//! `LAUNCH_RESERVE`), then it is `state_busy`.
use super::{
    dispatch_failure::{self as failure, Stage},
    dispatch_policy,
    dispatch_request::Admitted,
};
use hf_application::ctl::{
    state_inspect::{RootClass, StorePolicy, classify_root},
    task_run::RunFailure,
};
use hf_application::lease::{LeaseError, LeaseMode};
use hf_domain::{
    capture::FileIdentity,
    ctl::{
        inspect::{InspectReason, StateInspection},
        state_root::StateRoot,
    },
};
use hf_interfaces::ctl::state_codec::JsonStateCodec;
use hf_platform::{
    ctl::state_observer::FsStateObserver,
    task_runtime::raw::{PrivateRootError, open_private_root, private_root_error},
};
use hf_storage::{Limits, Store};
use std::{cell::RefCell, path::Path, time::Instant};

pub(super) struct Open<'a> {
    pub root: &'a StateRoot,
    pub admitted: &'a Admitted,
    pub deadline: Instant,
    pub cutoff: Instant,
}
enum Step {
    Done(Box<Store>),
    /// Classify again; `busy` says a lease, or an unfinished initialization, was seen.
    Again {
        busy: bool,
    },
}

/// The first check failed: the root exists but is not a private directory of the user.
fn root_mode_refused(path: &Path, error: &std::io::Error) -> RunFailure {
    if private_root_error(error) == PrivateRootError::LooseMode {
        return RunFailure::Refused(format!(
            "State root {} allows group or other access; it must be a directory owned by the \
             current user with no group or other permissions. No state was changed.",
            path.display()
        ));
    }
    RunFailure::Refused(format!(
        "State root {} must be an existing, non-symlinked directory at its canonical path, \
         owned by the current user, with no group or other permissions. No state was changed.",
        path.display()
    ))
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
fn private_identity(path: &Path) -> Result<Option<FileIdentity>, RunFailure> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => open_private_root(path)
            .map(|root| Some(root.identity().clone()))
            .map_err(|error| root_mode_refused(path, &error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(failure::refused()),
    }
}

/// Opens the root's store, or initializes the root, within the cutoff.
pub(super) fn open_checked(open: &Open<'_>) -> Result<Store, RunFailure> {
    let mut busy_seen = false;
    loop {
        if Instant::now() >= open.cutoff {
            return Err(failure::out_of_time());
        }
        #[cfg(test)]
        super::seams::open_hit(super::seams::OpenPoint::BeforeClassify);
        match step(open, busy_seen)? {
            Step::Done(store) => return Ok(*store),
            Step::Again { busy } => {
                busy_seen |= busy;
                std::thread::sleep(hf_storage::LOCK_RETRY);
            }
        }
    }
}

fn step(open: &Open<'_>, busy_seen: bool) -> Result<Step, RunFailure> {
    let path = Path::new(open.root.as_str());
    let identity = private_identity(path)?;
    match (classify(open.root), identity) {
        (RootClass::Absent, None) => create_missing(open, path),
        (RootClass::Empty, Some(identity)) => initialize_in_place(open, path, &identity),
        (RootClass::MarkedStore, Some(_)) => open_marked(open, path),
        (RootClass::Refused(inspection), _) if busy_seen && unfinished_write(inspection.reason) => {
            Ok(Step::Again { busy: false })
        }
        (RootClass::Refused(inspection), _) if unfinished_write(inspection.reason) => {
            probe_initializer(open, path, inspection)
        }
        (RootClass::Refused(inspection), _) => Err(RunFailure::State(inspection)),
        // The root changed between the two observations.
        _ => Ok(Step::Again { busy: false }),
    }
}

/// A first look that finds a root a write in progress could explain. A Rust initializer takes
/// `store.lock` before it writes any file, so with no `store.lock` none can be active and the
/// refusal stands (nothing is created). With one, it is tried exclusively without creating
/// it: `Busy` means an initializer may be at work (wait, like any `Busy`); otherwise the root
/// is classified again under the lease and only that refusal is final.
fn probe_initializer(
    open: &Open<'_>,
    path: &Path,
    inspection: StateInspection,
) -> Result<Step, RunFailure> {
    let lock = path.join("store.lock");
    if !std::fs::symlink_metadata(&lock).is_ok_and(|metadata| metadata.is_file()) {
        return Err(RunFailure::State(inspection));
    }
    match hf_platform::lease::shared().acquire(&lock, LeaseMode::Exclusive, false, open.deadline) {
        Err(LeaseError::Busy) => Ok(Step::Again { busy: true }),
        Err(_) => Err(RunFailure::State(inspection)),
        Ok(guard) => {
            let class = classify(open.root);
            drop(guard);
            match class {
                RootClass::Refused(inspection) => Err(RunFailure::State(inspection)),
                _ => Ok(Step::Again { busy: false }),
            }
        }
    }
}

/// A missing root has no recorded participants, so the caller is observed once more and
/// only then is the root created; a refusal creates nothing.
fn create_missing(open: &Open<'_>, path: &Path) -> Result<Step, RunFailure> {
    dispatch_policy::reobserve(&open.admitted.caller, open.deadline)
        .map_err(|_| failure::refused())?;
    let created = Store::initialize_runtime(
        path,
        Limits::default(),
        open.cutoff,
        hf_platform::lease::shared(),
        super::store_options::suppressed(),
    );
    match created {
        Ok(store) => Ok(Step::Done(Box::new(store))),
        Err(hf_storage::Error::Busy) => Ok(Step::Again { busy: true }),
        // The root appeared between the classification and the create: classify again.
        Err(hf_storage::Error::InvalidRoot) if std::fs::symlink_metadata(path).is_ok() => {
            Ok(Step::Again { busy: false })
        }
        Err(error) => Err(failure::storage(path, &error, Stage::Initialize)),
    }
}

/// An empty root is initialized under both exclusive leases. The classification is made
/// again under them; only a refusal found there is final.
fn initialize_in_place(
    open: &Open<'_>,
    path: &Path,
    identity: &FileIdentity,
) -> Result<Step, RunFailure> {
    dispatch_policy::reobserve(&open.admitted.caller, open.deadline)
        .map_err(|_| failure::refused())?;
    let seen = RefCell::new(None);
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
            let empty = class == RootClass::Empty;
            *seen.borrow_mut() = Some(class);
            empty
        },
    );
    match outcome {
        Ok(Some(store)) => Ok(Step::Done(Box::new(store))),
        Ok(None) => match seen.take() {
            Some(RootClass::Refused(inspection)) => Err(RunFailure::State(inspection)),
            // A store appeared, or the root vanished: the next pass opens or creates it.
            _ => Ok(Step::Again { busy: false }),
        },
        Err(hf_storage::Error::Busy) => Ok(Step::Again { busy: true }),
        Err(error) => Err(failure::storage(path, &error, Stage::Initialize)),
    }
}

/// Opens a marked store and inventories it. A store without its `task_dataset` row is
/// still being initialized: the pass repeats, like a busy lease, until the cutoff.
fn open_marked(open: &Open<'_>, path: &Path) -> Result<Step, RunFailure> {
    let mut stage = Stage::Open;
    let result = failure::retrying(open.cutoff, || {
        stage = Stage::Open;
        let store = Store::open_with(
            path,
            Limits::default(),
            open.deadline,
            hf_platform::lease::shared(),
            super::store_options::suppressed(),
        )?;
        #[cfg(test)]
        super::seams::open_hit(super::seams::OpenPoint::AfterMarkedOpen);
        if !store.task_dataset_present(open.deadline)? {
            return Ok(None);
        }
        stage = Stage::Verify;
        dispatch_policy::inventory(path, &store, &open.admitted.caller, open.deadline)?;
        Ok(Some(store))
    });
    match result {
        Ok(Some(store)) => Ok(Step::Done(Box::new(store))),
        Ok(None) => Ok(Step::Again { busy: true }),
        Err(error) => Err(failure::failure(path, &error, stage)),
    }
}
