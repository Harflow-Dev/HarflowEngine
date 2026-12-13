//! Existing-root task control; cancellation and the workflow definition mutations
//! (`workflow_mutation`, which applies the same caller authority) are the only ctl paths that
//! reach a write-capable Store.
use super::{caller_evidence, control_store, timestamp};
use hf_application::ctl::{
    state_inspect::{RootClass, StorePolicy, classify_root},
    task_control::{self, CancelReply, ControlFailure, ControlTarget, TaskControlPort},
    task_reads::{ProcessViewPort, ReadError, Reads, missing_resolution},
};
use hf_domain::{
    ctl::{caller::PidObservation, state_root::StateRoot},
    survivor::ReportingBinding,
    task_read::TaskId,
};
use hf_interfaces::ctl::state_codec::JsonStateCodec;
use hf_platform::{ctl::state_observer::FsStateObserver, task_runtime::caller::CallerObservation};
use hf_storage::{Limits, ReadSession, RootHold, Store};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

pub fn cancel_task(root: &StateRoot, raw: &str) -> Result<CancelReply, ControlFailure> {
    task_control::cancel(&Control::new(root, None), raw)
}
/// As `cancel_task`; `reads` supplies the status read context for the reporting read that
/// follows the committed request.
pub fn cancel_task_with<'a>(
    root: &'a StateRoot,
    raw: &str,
    reads: &'a ReadsFactory<'a>,
) -> Result<CancelReply, ControlFailure> {
    task_control::cancel(&Control::new(root, Some(reads)), raw)
}
pub fn resume_task(root: &StateRoot, raw: &str, text: Option<&str>) -> Result<(), ControlFailure> {
    task_control::resume(&Control::new(root, None), raw, text)
}
/// Builds the status read context at the time of the reporting read.
pub type ReadsFactory<'a> = dyn Fn() -> Option<Reads<'a>> + 'a;
pub(super) struct Control<'a> {
    pub(super) root: &'a StateRoot,
    deadline: Instant,
    caller: RefCell<Option<CallerObservation>>,
    pub(super) hold: RefCell<Option<RootHold>>,
    pub(super) reads: Option<&'a ReadsFactory<'a>>,
}
impl<'a> Control<'a> {
    fn new(root: &'a StateRoot, reads: Option<&'a ReadsFactory<'a>>) -> Self {
        Self {
            root,
            deadline: Instant::now() + Duration::from_secs(15),
            caller: RefCell::new(None),
            hold: RefCell::new(None),
            reads,
        }
    }
}
impl TaskControlPort for Control<'_> {
    fn authorize(&self) -> Result<(), ControlFailure> {
        if let Some(message) = super::control_authority::marker_refusal() {
            return Err(ControlFailure::Refused(message));
        }
        let caller = caller_evidence::current(self.deadline)
            .map_err(super::control_authority::observation_failure)?;
        if caller.chain.len() < 2 {
            return Err(super::control_authority::unconfirmed());
        }
        *self.caller.borrow_mut() = Some(caller);
        Ok(())
    }
    fn resolve(&self, raw: &str) -> Result<ControlTarget, ControlFailure> {
        let caller = self.caller.borrow();
        let caller = caller
            .as_ref()
            .ok_or_else(super::control_authority::unconfirmed)?;
        let policy = StorePolicy {
            schema_version: hf_storage::SCHEMA_VERSION,
            application_id: hf_storage::APPLICATION_ID,
        };
        match classify_root(&FsStateObserver, &JsonStateCodec, policy, self.root) {
            RootClass::Absent | RootClass::Empty => {
                let id =
                    TaskId::new(raw.into()).map_err(|_| ReadError::InvalidTaskId(raw.into()))?;
                return Err(ReadError::Resolution(missing_resolution(&id)).into());
            }
            RootClass::Refused(state) => return Err(ReadError::State(state).into()),
            RootClass::MarkedStore => (),
        }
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
        let mut result = Err(super::control_authority::unconfirmed());
        read.snapshot(self.deadline, |snapshot| {
            let denied = snapshot.mutation_candidates(
                &hf_interfaces::task_runtime::LaunchValidator {
                    digest: &hf_storage::Sha256Digest,
                },
                64,
            )?;
            if caller
                .chain
                .iter()
                .any(|link| denied.contains(&link.identity))
            {
                result = Err(super::control_authority::agent());
            } else if caller_evidence::current(self.deadline).ok().as_ref() != Some(caller) {
                result = Err(super::control_authority::unconfirmed());
            } else {
                result = task_control::resolve(&control_store::Snapshot(snapshot), raw);
            }
            Ok(())
        })
        .map_err(super::control_authority::inventory_failure)?;
        hold.revalidate().map_err(control_store::failure)?;
        *self.hold.borrow_mut() = Some(hold);
        result
    }
    fn request_cancel(
        &self,
        target: &ControlTarget,
    ) -> Result<(hf_domain::task_lifecycle::CancelRequestOutcome, String), ControlFailure> {
        let hold = self.hold.borrow();
        let hold = hold
            .as_ref()
            .ok_or_else(super::control_authority::unconfirmed)?;
        loop {
            match self.request_once(target, hold) {
                Ok(reply) => return Ok(reply),
                Err(
                    AttemptFailure::Open(hf_storage::Error::Busy)
                    | AttemptFailure::Request(hf_storage::Error::Busy),
                ) => {
                    let pause = Duration::from_millis(5);
                    if Instant::now()
                        .checked_add(pause)
                        .is_none_or(|next| next >= self.deadline)
                    {
                        return Err(control_store::failure(hf_storage::Error::Busy));
                    }
                    std::thread::sleep(pause);
                }
                Err(AttemptFailure::Open(error)) => return Err(control_store::failure(error)),
                Err(AttemptFailure::Request(error)) => return Err(request_failure(error)),
                Err(AttemptFailure::Control(error)) => return Err(error),
            }
        }
    }
    fn reporting(&self, target: &ControlTarget) -> Option<ReportingBinding> {
        self.read_reporting(target)
    }
    fn observe_process(&self, pid: u32) -> PidObservation {
        if Instant::now() >= self.deadline {
            return PidObservation::Unknown;
        }
        hf_platform::process::PsProcessView::system().observe(pid)
    }
}

fn request_timestamp() -> Result<String, ControlFailure> {
    let invalid = || ControlFailure::InvalidParams("Current time cannot be established.".into());
    let mut at = timestamp().map_err(|_| invalid())?;
    if at.len() > 128
        || !at.ends_with("+00:00")
        || hf_domain::timestamp::parse_micros(&at).is_none()
    {
        return Err(invalid());
    }
    at.truncate(at.len() - 6);
    at.push('Z');
    Ok(at)
}

// Only the storage layer's exact Busy error is eligible for a pre-effect retry.
enum AttemptFailure {
    Open(hf_storage::Error),
    Request(hf_storage::Error),
    Control(ControlFailure),
}
impl From<ControlFailure> for AttemptFailure {
    fn from(error: ControlFailure) -> Self {
        Self::Control(error)
    }
}
impl Control<'_> {
    fn validate_write_caller(
        &self,
        hold: &RootHold,
    ) -> Result<hf_platform::task_runtime::raw::PrivateRoot, ControlFailure> {
        if Instant::now() >= self.deadline {
            return Err(control_store::failure(hf_storage::Error::DeadlineExceeded));
        }
        hold.revalidate().map_err(control_store::failure)?;
        let private = control_store::private_root(self.root, hold)?;
        if let Some(message) = super::control_authority::marker_refusal() {
            return Err(ControlFailure::Refused(message));
        }
        let caller = self.caller.borrow();
        if caller.is_none()
            || caller_evidence::current(self.deadline).ok().as_ref() != caller.as_ref()
        {
            return Err(super::control_authority::unconfirmed());
        }
        Ok(private)
    }
    fn request_once(
        &self,
        target: &ControlTarget,
        hold: &RootHold,
    ) -> Result<(hf_domain::task_lifecycle::CancelRequestOutcome, String), AttemptFailure> {
        let _private = self.validate_write_caller(hold)?;
        #[cfg(test)]
        super::seams::control_write(
            super::seams::ControlWriteStage::BeforeOpen,
            &target.id,
            self.deadline,
        )
        .map_err(AttemptFailure::Open)?;
        // `suppressed()` takes `io.lock` once: a busy lock is `Busy` here, and this caller
        // retries a `Busy` open itself, so no second wait mechanism is added.
        let store = Store::open_with(
            self.root.as_str(),
            Limits::default(),
            self.deadline,
            hf_platform::lease::shared(),
            super::store_options::suppressed(),
        )
        .map_err(AttemptFailure::Open)?;
        if store.identity() != hold.identity() {
            return Err(AttemptFailure::Open(hf_storage::Error::Replaced));
        }
        let _confirmed_private = self.validate_write_caller(hold)?;
        let at = request_timestamp()?;
        #[cfg(test)]
        super::seams::control_write(
            super::seams::ControlWriteStage::BeforeRequest,
            &target.id,
            self.deadline,
        )
        .map_err(AttemptFailure::Request)?;
        let outcome = store
            .request_task_cancel(&target.id, &at, self.deadline)
            .map_err(AttemptFailure::Request)?;
        Ok((outcome, at))
    }
}
fn request_failure(error: hf_storage::Error) -> ControlFailure {
    match error {
        hf_storage::Error::CommitOutcomeUnknown => ControlFailure::Unknown(
            "Cancel request commit outcome is unknown. Retrying cancel is safe.".into(),
        ),
        hf_storage::Error::StaleOwnership
        | hf_storage::Error::InvalidOwnership
        | hf_storage::Error::OwnershipConflict => {
            ControlFailure::InvalidParams("Lifecycle binding mismatch.".into())
        }
        other => control_store::failure(other),
    }
}
