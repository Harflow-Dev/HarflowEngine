//! Immutable pre-effect request, process and binary observations.
use super::{
    Error,
    dispatch_policy::{Validated, environment, validate_request},
};
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest},
    ctl::{state_inspect::OperationIdPort, task_run::RunRequest},
    owner_runtime::DigestPort,
};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::{
    backend_capabilities::Enforcement,
    launch_options::{ClaudePromptPolicy, LaunchBackend, LaunchOptions, StdinShape},
    ownership::{Digest, Id},
    prepared_launch::BinaryPin,
    recovery::SourceStamp,
    task_launch::CliSessionId,
    task_lifecycle::LifecycleBinding,
    task_read::TaskId,
    task_runtime::ProductionInvitation,
};
use hf_interfaces::task_runtime::{DeclaredLaunch, LaunchMetadata};
use hf_platform::task_runtime::caller::CallerObservation;
use std::{ffi::OsString, path::PathBuf, time::Instant};
pub(super) struct Admitted {
    pub repo: PathBuf,
    pub caller: CallerObservation,
    pub environment: Vec<(String, String)>,
    pub metadata: Vec<u8>,
    pub admission: super::idle_admission::Admission,
    invocation_digest: Digest,
    task: TaskId,
    session: CliSessionId,
    operation: Id,
    reservation: Id,
    attempt: Id,
    ownership_session: Id,
    backend: BinaryPin,
    ctl: BinaryPin,
    prompt_digest: Digest,
    environment_digest: Digest,
}
fn fresh() -> Result<String, Error> {
    hf_platform::ctl::operation_id::OsOperationIds
        .fresh()
        .ok_or(Error::Refused)
}
fn id() -> Result<Id, Error> {
    Id::new(fresh()?).map_err(|_| Error::Refused)
}
fn fresh_session() -> Result<CliSessionId, Error> {
    let raw = fresh()?;
    let uuid = format!(
        "{}-{}-4{}-a{}-{}",
        &raw[..8],
        &raw[8..12],
        &raw[13..16],
        &raw[17..20],
        &raw[20..]
    );
    CliSessionId::new(uuid).map_err(|_| Error::Refused)
}
pub(super) fn admit(request: &RunRequest, deadline: Instant) -> Result<Admitted, Error> {
    admit_with_policy(request, deadline, crate::prompt_policy::selected())
}
pub(super) fn admit_with_policy(
    request: &RunRequest,
    deadline: Instant,
    policy: ClaudePromptPolicy,
) -> Result<Admitted, Error> {
    let Validated { repo, options } = validate_request(request)?;
    let caller = super::caller_evidence::current(deadline)?;
    if caller.chain.len() < 2 {
        return Err(Error::Refused);
    }
    let (environment, encoded) = environment()?;
    let env_os: Vec<_> = environment
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    let selection = hf_platform::backend_launch::observe_selection(
        hf_platform::backend_launch::BackendProgram::Claude,
        &env_os,
        &hf_storage::Sha256Digest,
        deadline,
    );
    #[cfg(test)]
    let selection = super::seams::backend_pin(selection);
    let backend = selection.map_err(|_| Error::Refused)?;
    let executable = std::fs::canonicalize(std::env::current_exe()?)?;
    let ctl = hf_platform::backend_launch::observe_binary_pin(
        &executable,
        &hf_storage::Sha256Digest,
        deadline,
    )
    .map_err(|_| Error::Refused)?;
    let session = fresh_session()?;
    let task = TaskId::new(fresh()?).map_err(|_| Error::Refused)?;
    let planned = plan_launch(request, &repo, &session, &options, policy)?;
    let invocation_digest =
        super::invocation_digest_for(&options, planned.shape, &planned.template);
    let declared = DeclaredLaunch {
        requirement: request.background_requirement,
        launch: options.clone(),
        shape: planned.shape,
        backend: LaunchBackend::Claude(policy),
    };
    let legacy = declared.is_legacy();
    let admission = super::idle_admission::Admission::Declared(declared);
    let launch = (!legacy).then_some(LaunchMetadata {
        options,
        shape: planned.shape,
        enforcement: planned.enforcement,
        backend: LaunchBackend::Claude(policy),
    });
    let metadata = metadata(request, &caller, &task, &session, &admission, launch)?;
    Ok(Admitted {
        repo,
        caller,
        environment,
        metadata,
        admission,
        invocation_digest,
        task,
        session,
        operation: id()?,
        reservation: id()?,
        attempt: id()?,
        ownership_session: id()?,
        backend,
        ctl,
        prompt_digest: hf_storage::Sha256Digest.digest_parts(&[request.prompt.as_bytes()]),
        environment_digest: hf_storage::Sha256Digest.digest_parts(&[&encoded]),
    })
}
pub(super) fn invitation(a: &Admitted, source: SourceStamp) -> Result<ProductionInvitation, Error> {
    Ok(ProductionInvitation {
        binding: LifecycleBinding {
            task: a.task.clone(),
            operation: a.operation.clone(),
            attempt: a.attempt.clone(),
            generation: source.generation.clone(),
        },
        reservation: a.reservation.clone(),
        ownership_session: a.ownership_session.clone(),
        session: Some(a.session.clone()),
        source,
        caller: a.caller.chain[1].identity.clone(),
        dispatcher: a.caller.chain[0].identity.clone(),
        ctl: a.ctl.clone(),
        backend: a.backend.clone(),
        cwd: a.repo.to_str().ok_or(Error::Refused)?.into(),
        environment_digest: a.environment_digest.clone(),
        prompt_digest: a.prompt_digest.clone(),
        metadata_digest: hf_storage::Sha256Digest.digest_parts(&[&a.metadata]),
        configuration_digest: a.admission.configuration()?,
        invocation_digest: a.invocation_digest.clone(),
        expected_version: hf_backends::backend_launch::CLAUDE_VERSION.into(),
    })
}
fn metadata(
    request: &RunRequest,
    caller: &CallerObservation,
    task: &TaskId,
    session: &CliSessionId,
    admission: &super::idle_admission::Admission,
    launch: Option<LaunchMetadata>,
) -> Result<Vec<u8>, Error> {
    let parent = &caller.chain[1].identity;
    let metadata = hf_interfaces::task_runtime::encode_metadata(
        &hf_interfaces::task_runtime::InitialLaunchMetadata {
            task: task.clone(),
            session: Some(session.clone()),
            repo: request.repo.clone(),
            title: None,
            model: launch.as_ref().and_then(|l| l.options.model.clone()),
            created_at: super::timestamp()?,
            caller_reference: format!(
                "{}:{}:{}:{}",
                parent.pid(),
                parent.start_seconds(),
                parent.start_microseconds(),
                parent.boot_uuid()
            ),
            configuration_reference: admission.configuration()?.as_str().into(),
            launch,
        },
    )
    .map_err(|_| Error::Refused)?;
    Ok(metadata)
}

/// The argument budget of hf-platform `SpawnSpec::validate`.
const MAX_SPAWN_ARGS: usize = 128;
const MAX_SPAWN_ARG_BYTES: usize = 65_536;
/// A launch plan as the dispatcher derives it: the owner re-derives the same values.
struct Planned {
    shape: StdinShape,
    template: Vec<String>,
    enforcement: Enforcement,
}
/// Plans and verifies the launch the request asks for, before any state exists.
fn plan_launch(
    request: &RunRequest,
    repo: &std::path::Path,
    session: &CliSessionId,
    options: &LaunchOptions,
    policy: ClaudePromptPolicy,
) -> Result<Planned, Error> {
    let codec = super::binding::LiveCodec;
    let planner = ClaudeLaunch::with_policy(&codec, policy);
    let cwd = repo.to_str().ok_or(Error::Refused)?;
    let launch = LaunchRequest {
        session: Some(session),
        prompt: &request.prompt,
        cwd,
        options,
    };
    let plan = planner.plan(&launch).map_err(|_| Error::Refused)?;
    planner.verify(&launch, &plan).map_err(|_| Error::Refused)?;
    // Refused before T0 what the owner's spawn would refuse after it: the argument budget of
    // `SpawnSpec::validate`, counted the same way. The environment is bounded separately.
    let argument_bytes = plan
        .args
        .iter()
        .try_fold(0_usize, |sum, arg| sum.checked_add(arg.len()));
    if plan.args.len() > MAX_SPAWN_ARGS || argument_bytes.is_none_or(|n| n > MAX_SPAWN_ARG_BYTES) {
        return Err(Error::Refused);
    }
    let enforcement = planner
        .enforcement(cwd, options)
        .map_err(|_| Error::Refused)?;
    Ok(Planned {
        shape: plan.shape(),
        template: plan.template().ok_or(Error::Refused)?.to_vec(),
        enforcement,
    })
}
