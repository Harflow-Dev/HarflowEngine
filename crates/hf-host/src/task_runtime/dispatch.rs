//! Public admission and a single private T0; no backend is executed here.
use super::{HeldRoot, dispatch_request::Admitted};
use super::{
    dispatch_failure::{self as failure, LAUNCH_RESERVE, Stage, refused},
    dispatch_open::{Open, open_checked},
};
use hf_application::{
    ctl::task_run::{RunFailure, RunRequest},
    owner_runtime::DigestPort,
};
use hf_domain::{
    ctl::state_root::StateRoot,
    ownership::PreparedRequest,
    task_runtime::{LaunchIntentCreate, ProductionInvitation},
};
use hf_platform::task_runtime::raw::{PrivateRootError, open_private_root, private_root_error};
use hf_storage::{RootHold, Store};
use std::{
    path::Path,
    time::{Duration, Instant},
};
/// The root failed the same predicate after initialization or changed identity.
fn root_changed_refused(path: &Path, error: Option<&std::io::Error>) -> RunFailure {
    if error.is_some_and(|e| private_root_error(e) == PrivateRootError::LooseMode) {
        return RunFailure::Refused(format!(
            "State root {} allows group or other access; it must be owned by the current user \
             with no group or other permissions. No launch intent was recorded.",
            path.display()
        ));
    }
    RunFailure::Refused(format!(
        "State root {} must be an existing, non-symlinked directory at its canonical path, \
         owned by the current user, with no group or other permissions, and unchanged since \
         it was opened. No launch intent was recorded.",
        path.display()
    ))
}
fn unknown() -> RunFailure {
    RunFailure::Unknown(
        "Launch outcome is unknown; execution may exist. Do not retry automatically.".into(),
    )
}
/// A failed T0. `Busy` and `DeadlineExceeded` come only before the transaction begins (the
/// `io.lock` or claim acquisition, or the read-only qualification), so nothing was
/// recorded: `state_busy`. Any other failure leaves the outcome unknown.
fn prepare_failure(error: super::Error) -> RunFailure {
    match error {
        super::Error::Storage(
            error @ (hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded),
        ) => failure::busy_before_t0(&error),
        _ => unknown(),
    }
}
/// The post-T0 wait for the owner's reply: the owner's startup budget plus 5 s for its
/// spawn and exec latency.
const LAUNCH_WAIT: Duration = Duration::from_secs(35);
/// Process-bound entry: the caller must exit ctl immediately after rendering its reply.
/// Retained original owner wait custody is intentionally kept until that process exit.
pub fn run_for_ctl_exit(root: &StateRoot, request: &RunRequest) -> Result<String, RunFailure> {
    let budget = Duration::from_secs(15);
    #[cfg(test)]
    let budget = super::seams::run_budget(budget);
    let deadline = Instant::now() + budget;
    // Busy roots are retried only until the launch reserve begins.
    let cutoff = deadline
        .checked_sub(LAUNCH_RESERVE)
        .unwrap_or_else(Instant::now);
    let admitted =
        super::dispatch_request::admit(request, deadline).map_err(|e| failure::admission(&e))?;
    let path = Path::new(root.as_str());
    super::dispatch_policy::preflight(path, &admitted.repo).map_err(|_| refused())?;
    let store = open_checked(&Open {
        root,
        admitted: &admitted,
        deadline,
        cutoff,
    })?;
    commit_and_launch(path, store, admitted, request, (deadline, cutoff))
}
/// Commits the prepared launch intent and hands custody to the original owner.
/// `times` is the command deadline and the cutoff of busy retries before the launch reserve.
fn commit_and_launch(
    path: &Path,
    store: Store,
    admitted: Admitted,
    request: &RunRequest,
    times: (Instant, Instant),
) -> Result<String, RunFailure> {
    let (deadline, cutoff) = times;
    let verify = |error: &super::Error| failure::failure(path, error, Stage::Verify);
    let original = failure::retrying(cutoff, || {
        RootHold::open(path, deadline, hf_platform::lease::shared()).map_err(super::Error::from)
    })
    .map_err(|error| verify(&error))?;
    let Launch {
        invitation,
        preparation,
        intent,
    } = build_launch(&admitted, request, original.source_stamp().clone())?;
    let hold = failure::retrying(cutoff, || HeldRoot::open(path, &invitation, deadline))
        .map_err(|error| verify(&error))?;
    if super::caller_evidence::current(deadline).ok().as_ref() != Some(&admitted.caller) {
        return Err(refused());
    }
    original.revalidate().map_err(|_| refused())?;
    #[cfg(test)]
    super::seams::dispatch_hit(
        super::seams::DispatchPoint::BeforeIntentRootCheck,
        &invitation.binding,
    )
    .map_err(|_| refused())?;
    // The root may have been created by initialization above; it must still be the private
    // directory the stamp names before any launch intent is recorded.
    match open_private_root(path) {
        Ok(root) if root.identity() == &original.source_stamp().root => {}
        Ok(_) => return Err(root_changed_refused(path, None)),
        Err(error) => return Err(root_changed_refused(path, Some(&error))),
    }
    // T0 is never attempted on a nearly exhausted deadline: `state_busy` stays pre-T0.
    if Instant::now() >= cutoff {
        return Err(failure::out_of_time());
    }
    drop(store);
    // Once attempted, a missing transaction acknowledgement is conservatively unknown.
    super::prepare(&hold, &preparation, &intent, deadline, cutoff).map_err(prepare_failure)?;
    #[cfg(test)]
    super::seams::dispatch_hit(super::seams::DispatchPoint::AfterT0, &invitation.binding)
        .map_err(|_| unknown())?;
    // After T0 the whole launch (owner spawn, send and reply wait) has its own window,
    // longer than the owner's 30-second startup budget, instead of the rest of `deadline`.
    let launch_wait = LAUNCH_WAIT;
    #[cfg(test)]
    let launch_wait = super::seams::launch_budget(launch_wait);
    super::dispatch_child::launch(
        path,
        hold,
        invitation,
        intent,
        admitted.environment,
        Instant::now() + launch_wait,
        &preparation.payload,
    )
    .map_err(classify)
}
struct Launch {
    invitation: ProductionInvitation,
    preparation: PreparedRequest,
    intent: LaunchIntentCreate,
}
/// The invitation, its prepared T0 request and the launch intent of one admitted run.
fn build_launch(
    admitted: &Admitted,
    request: &RunRequest,
    source: hf_domain::recovery::SourceStamp,
) -> Result<Launch, RunFailure> {
    let invitation =
        super::dispatch_request::invitation(admitted, source).map_err(|_| refused())?;
    let payload = admitted
        .admission
        .encode(&invitation)
        .map_err(|_| refused())?;
    let preparation = PreparedRequest {
        operation: invitation.binding.operation.clone(),
        session: invitation.ownership_session.clone(),
        reservation: invitation.reservation.clone(),
        attempt: invitation.binding.attempt.clone(),
        generation: invitation.binding.generation.clone(),
        digest: hf_storage::Sha256Digest.digest_parts(&[&payload]),
        payload,
    };
    let intent = LaunchIntentCreate {
        task: invitation.binding.task.clone(),
        metadata: admitted.metadata.clone(),
        metadata_digest: invitation.metadata_digest.clone(),
        prompt: request.prompt.clone(),
        prompt_digest: invitation.prompt_digest.clone(),
    };
    Ok(Launch {
        invitation,
        preparation,
        intent,
    })
}
pub(super) fn classify(error: super::Error) -> RunFailure {
    match error {
        super::Error::NotStarted(reason) => {
            RunFailure::Refused(format!("Task did not start: {reason}."))
        }
        _ => unknown(),
    }
}
