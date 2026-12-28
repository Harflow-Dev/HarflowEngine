//! Immutable pre-effect request, process and binary observations.
use super::{
    Error,
    dispatch_policy::{Validated, environment_for, validate_request},
    launch_backend,
};
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest},
    ctl::{state_inspect::OperationIdPort, task_run::RunRequest},
    owner_runtime::DigestPort,
};
use hf_domain::{
    backend_capabilities::Enforcement,
    launch_options::{ClaudePromptPolicy, LaunchBackend, StdinShape},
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
    session: Option<CliSessionId>,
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
    let Validated {
        repo,
        options,
        backend: launch_backend,
    } = validate_request(request, policy)?;
    let caller = super::caller_evidence::current(deadline)?;
    if caller.chain.len() < 2 {
        return Err(Error::Refused);
    }
    let (environment, encoded) = environment_for(launch_backend, std::env::vars_os())?;
    let env_os: Vec<_> = environment
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    let (backend, ctl) = binary_pins(launch_backend, &env_os, deadline)?;
    let session = launch_backend
        .chooses_session()
        .then(fresh_session)
        .transpose()?;
    let task = TaskId::new(fresh()?).map_err(|_| Error::Refused)?;
    let roots = configured_roots(launch_backend, &env_os);
    let planner = launch_backend::planner(launch_backend, roots);
    let planned = plan_launch(
        &LaunchRequest {
            session: session.as_ref(),
            prompt: &request.prompt,
            cwd: repo.to_str().ok_or(Error::Refused)?,
            options: &options,
        },
        planner.as_ref(),
    )?;
    let invocation_digest =
        super::invocation_digest_for(&options, planned.shape, &planned.template);
    let declared = DeclaredLaunch {
        requirement: request.background_requirement,
        launch: options.clone(),
        shape: planned.shape,
        backend: launch_backend,
    };
    let legacy = declared.is_legacy();
    let admission = super::idle_admission::Admission::Declared(declared);
    let launch = (!legacy).then_some(LaunchMetadata {
        options,
        shape: planned.shape,
        enforcement: planned.enforcement,
        backend: launch_backend,
    });
    let metadata = metadata(
        request,
        &caller,
        &task,
        session.as_ref(),
        &admission,
        launch,
    )?;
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
fn binary_pins(
    backend: LaunchBackend,
    environment: &[(OsString, OsString)],
    deadline: Instant,
) -> Result<(BinaryPin, BinaryPin), Error> {
    let selection = hf_platform::backend_launch::observe_selection(
        launch_backend::program(backend),
        environment,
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
    Ok((backend, ctl))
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
        session: a.session.clone(),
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
        expected_version: launch_backend::version(a.admission.backend()).into(),
    })
}
fn metadata(
    request: &RunRequest,
    caller: &CallerObservation,
    task: &TaskId,
    session: Option<&CliSessionId>,
    admission: &super::idle_admission::Admission,
    launch: Option<LaunchMetadata>,
) -> Result<Vec<u8>, Error> {
    let parent = &caller.chain[1].identity;
    encode_launch_metadata(&hf_interfaces::task_runtime::InitialLaunchMetadata {
        task: task.clone(),
        session: session.cloned(),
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
    })
}

fn encode_launch_metadata(
    metadata: &hf_interfaces::task_runtime::InitialLaunchMetadata,
) -> Result<Vec<u8>, Error> {
    let encoded =
        hf_interfaces::task_runtime::encode_metadata(metadata).map_err(|_| Error::Refused)?;
    if metadata.backend() == LaunchBackend::Codex {
        hf_interfaces::task_runtime::preflight_projections(metadata, &encoded)
            .map_err(|_| Error::Refused)?;
    }
    Ok(encoded)
}

pub(super) fn configured_roots(
    backend: LaunchBackend,
    environment: &[(OsString, OsString)],
) -> Vec<String> {
    if backend == LaunchBackend::Codex {
        hf_platform::codex_settings::read_codex_config(environment)
            .as_deref()
            .map(hf_interfaces::codex_config::configured_writable_roots)
            .unwrap_or_default()
    } else {
        Vec::new()
    }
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
    launch: &LaunchRequest<'_>,
    planner: &dyn BackendLaunchPlanner,
) -> Result<Planned, Error> {
    let plan = planner.plan(launch).map_err(|_| Error::Refused)?;
    planner.verify(launch, &plan).map_err(|_| Error::Refused)?;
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
        .enforcement(launch.cwd, launch.options)
        .map_err(|_| Error::Refused)?;
    Ok(Planned {
        shape: plan.shape(),
        template: plan.template().ok_or(Error::Refused)?.to_vec(),
        enforcement,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hf_domain::launch_options::{Freedom, LaunchOptions};
    use hf_interfaces::task_runtime::InitialLaunchMetadata;

    #[test]
    fn codex_projection_limit_is_checked_in_dispatch_admission() {
        let options = LaunchOptions {
            freedom: Freedom::WriteInRepo,
            ..LaunchOptions::legacy()
        };
        let make_metadata = |length: usize| InitialLaunchMetadata {
            task: TaskId::new("task".into()).unwrap(),
            session: None,
            repo: "/repo".into(),
            title: None,
            model: None,
            created_at: "2026-12-28T00:00:00Z".into(),
            caller_reference: "caller".into(),
            configuration_reference: "a".repeat(64),
            launch: Some(LaunchMetadata {
                options: options.clone(),
                shape: StdinShape::Positional,
                backend: LaunchBackend::Codex,
                enforcement: launch_backend::planner(
                    LaunchBackend::Codex,
                    vec![format!("/{}", "x".repeat(length))],
                )
                .enforcement("/repo", &options)
                .unwrap(),
            }),
        };
        let (mut fits, mut exceeds) = (0, 16_384);
        assert!(encode_launch_metadata(&make_metadata(fits)).is_ok());
        while exceeds - fits > 1 {
            let midpoint = (fits + exceeds) / 2;
            if encode_launch_metadata(&make_metadata(midpoint)).is_ok() {
                fits = midpoint;
            } else {
                exceeds = midpoint;
            }
        }
        let metadata = make_metadata(exceeds);
        assert!(hf_interfaces::task_runtime::encode_metadata(&metadata).is_ok());
        assert!(matches!(
            encode_launch_metadata(&metadata),
            Err(Error::Refused)
        ));
    }
}
