//! Pre-effect request validation, environment capture and caller inventory.
use super::Error;
use hf_application::{backend_launch::check_launch_options, ctl::task_run::RunRequest};
use hf_backends::claude::CLAUDE_CAPABILITIES;
use hf_domain::{
    environment::environment_fits,
    launch_options::{ClaudePromptPolicy, LaunchBackend, LaunchOptions},
    text::py_is_blank,
};
use hf_platform::task_runtime::caller::CallerObservation;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Instant,
};
pub(super) fn preflight(root: &Path, repo: &Path) -> Result<(), Error> {
    let temporary = std::env::temp_dir();
    hf_platform::task_runtime::space::preflight(
        &[root, repo, &temporary],
        Instant::now() + std::time::Duration::from_secs(2),
    )?;
    Ok(())
}
pub(super) fn inventory(
    _root: &Path,
    store: &hf_storage::Store,
    caller: &CallerObservation,
    deadline: Instant,
) -> Result<(), Error> {
    let denied = store.runtime_mutation_candidates(
        &hf_interfaces::task_runtime::LaunchValidator {
            digest: &hf_storage::Sha256Digest,
        },
        64,
        deadline,
    )?;
    if caller
        .chain
        .iter()
        .any(|link| denied.contains(&link.identity))
    {
        return Err(Error::Refused);
    }
    let ordinary = store.ordinary_runtime_mutation_candidates(64, deadline)?;
    if caller
        .chain
        .iter()
        .any(|link| ordinary.contains(&link.identity))
    {
        return Err(Error::Refused);
    }
    reobserve(caller, deadline)
}
/// The caller observed again must equal the admitted observation.
pub(super) fn reobserve(caller: &CallerObservation, deadline: Instant) -> Result<(), Error> {
    if super::caller_evidence::current(deadline)? != *caller {
        return Err(Error::Refused);
    }
    Ok(())
}

pub(super) fn worker_marked() -> bool {
    hf_application::worker_marker::worker_marked(&|key| {
        std::env::var_os(key).map(|value| value.as_encoded_bytes().to_vec())
    })
}
/// A request that passed every pre-effect check; the options are re-derived, never trusted.
pub(super) struct Validated {
    pub repo: PathBuf,
    pub backend: LaunchBackend,
    pub options: LaunchOptions,
}
pub(super) fn validate_request(
    request: &RunRequest,
    policy: ClaudePromptPolicy,
) -> Result<Validated, Error> {
    if worker_marked() {
        return Err(Error::Refused);
    }
    // Fail closed: the ctl gate already ran this; an inconsistent request never reaches T0.
    let (backend, capabilities) = match request.backend.as_str() {
        "claude" => (LaunchBackend::Claude(policy), &CLAUDE_CAPABILITIES),
        "codex" => (
            LaunchBackend::Codex,
            &hf_backends::codex::CODEX_CAPABILITIES,
        ),
        _ => return Err(Error::Refused),
    };
    let options =
        check_launch_options(capabilities, &request.raw_options()).map_err(|_| Error::Refused)?;
    if py_is_blank(&request.prompt)
        || request.prompt.len() > 1_048_576
        || request.prompt.contains('\0')
        || request.model.as_deref().is_some_and(|m| {
            m.len() > 2048 || m.starts_with('-') || m.chars().any(char::is_control)
        })
    {
        return Err(Error::Refused);
    }
    let repo = std::fs::canonicalize(&request.repo)?;
    if !repo.is_dir()
        || repo != Path::new(&request.repo)
        || !repo.is_absolute()
        || request.repo.len() > 4096
        || request.repo.chars().any(char::is_control)
    {
        return Err(Error::Refused);
    }
    Ok(Validated {
        repo,
        options,
        backend,
    })
}

type EncodedEnvironment = (Vec<(String, String)>, Vec<u8>);
pub(super) fn environment_for(
    backend: LaunchBackend,
    values: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<EncodedEnvironment, Error> {
    environment_from(values.into_iter().filter(|(key, _)| {
        backend != LaunchBackend::Codex || codex_environment_name(key.as_encoded_bytes())
    }))
}

fn codex_environment_name(key: &[u8]) -> bool {
    key.starts_with(b"LC_")
        || matches!(
            key,
            b"HOME"
                | b"PATH"
                | b"CODEX_HOME"
                | b"TMPDIR"
                | b"LANG"
                | b"HTTP_PROXY"
                | b"HTTPS_PROXY"
                | b"ALL_PROXY"
                | b"NO_PROXY"
                | b"http_proxy"
                | b"https_proxy"
                | b"all_proxy"
                | b"no_proxy"
                | b"SSL_CERT_FILE"
                | b"SSL_CERT_DIR"
                | b"CODEX_CA_CERTIFICATE"
        )
}
/// Orders, bounds and encodes a caller environment. Non-UTF-8 text and key-shape failures
/// are the generic refusal; only the count and size bounds have their own error.
pub(super) fn environment_from(
    values: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<EncodedEnvironment, Error> {
    let mut environment: Vec<(String, String)> = values
        .into_iter()
        .map(|(k, v)| {
            Ok((
                k.into_string().map_err(|_| Error::Refused)?,
                v.into_string().map_err(|_| Error::Refused)?,
            ))
        })
        .collect::<Result<_, Error>>()?;
    environment.sort();
    if environment
        .iter()
        .any(|(k, _)| k.is_empty() || k.contains('='))
        || environment.windows(2).any(|pair| pair[0].0 == pair[1].0)
    {
        return Err(Error::Refused);
    }
    environment_fits(environment.iter().map(|(k, v)| (k.len(), v.len())))
        .map_err(|_| Error::EnvironmentBounds)?;
    let encoded = hf_interfaces::task_runtime::encode_environment(&environment)
        .map_err(|_| Error::Refused)?;
    Ok((environment, encoded))
}
