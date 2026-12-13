//! The read path: where the configuration is, whether the harness supports it, and the entries.
use super::port::AllowlistPort;
use crate::setup::port::{EnvValue, FileRead, RunRequest};
use hf_domain::{
    mcp_allowlist::{
        Allowlist, CURSOR_DETAIL, GLOBAL_DETAIL, INSTALL_OPENCODE, NEWER_OPENCODE,
        UNVERIFIED_OPENCODE,
        backend::{Backend, join},
        entries::entries,
        version::major_is_two_or_more,
    },
    setup::{
        pypath::home_dir,
        pystr::{universal_newlines, utf8_error_text},
    },
};

/// `allowlist_error`: the text of the failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowlistError(pub String);

fn env_text(port: &dyn AllowlistPort, name: &str) -> Result<Option<String>, AllowlistError> {
    match port.env(name) {
        EnvValue::Unset => Ok(None),
        EnvValue::Utf8(value) => Ok(Some(value)),
        EnvValue::Other => Err(AllowlistError(format!("{name} is not valid UTF-8"))),
    }
}

fn config_path(port: &dyn AllowlistPort, backend: Backend) -> Result<String, AllowlistError> {
    let location = backend.location();
    let over = match location.var {
        Some(name) => env_text(port, name)?,
        None => None,
    };
    let home = if over.is_some() {
        None
    } else {
        let home = home_dir(env_text(port, "HOME")?.as_deref());
        Some(home.ok_or_else(|| AllowlistError("Could not determine home directory.".into()))?)
    };
    let directory = location
        .directory(over.as_deref(), home.as_deref())
        .unwrap_or_default();
    if let Some(name) = location.preferred {
        let path = join(&directory, name);
        if port.exists(&path).map_err(AllowlistError)? {
            return Ok(path);
        }
    }
    Ok(join(&directory, location.file))
}

/// Why the harness cannot be read or edited, when it cannot.
fn unsupported(
    port: &dyn AllowlistPort,
    backend: Backend,
) -> Result<Option<&'static str>, AllowlistError> {
    match backend {
        Backend::Cursor => Ok(Some(CURSOR_DETAIL)),
        Backend::Opencode => probe_opencode(port),
        _ => Ok(None),
    }
}

/// Any run that did not complete cleanly cannot say what the schema is.
fn probe_opencode(port: &dyn AllowlistPort) -> Result<Option<&'static str>, AllowlistError> {
    let Some(binary) = port.which("opencode") else {
        return Ok(Some(INSTALL_OPENCODE));
    };
    let outcome = port.run(&RunRequest {
        argv: vec![binary, "--version".to_owned()],
        cwd: None,
        stdin_null: false,
        timeout_seconds: 5,
    });
    if outcome.launch_error.is_some()
        || outcome.timed_out
        || outcome.overflow
        || outcome.capture_incomplete
        || outcome.capture_error.is_some()
        || outcome.cleanup_error.is_some()
    {
        return Ok(Some(UNVERIFIED_OPENCODE));
    }
    for stream in [&outcome.stdout, &outcome.stderr] {
        if let Some(message) = utf8_error_text(stream) {
            return Err(AllowlistError(message));
        }
    }
    let text = String::from_utf8_lossy(&outcome.stdout);
    match (outcome.exit, major_is_two_or_more(&text)) {
        (Some(0), Some(false)) => Ok(None),
        (Some(0), Some(true)) => Ok(Some(NEWER_OPENCODE)),
        _ => Ok(Some(UNVERIFIED_OPENCODE)),
    }
}

fn read_raw(port: &dyn AllowlistPort, path: &str) -> Result<String, AllowlistError> {
    match port.read_file(path) {
        FileRead::Missing => Ok(String::new()),
        FileRead::Text(text) => Ok(universal_newlines(&text)),
        FileRead::Failed(message) | FileRead::NotUtf8(message) => Err(AllowlistError(message)),
    }
}

fn decode(
    port: &dyn AllowlistPort,
    backend: Backend,
    raw: &str,
) -> Result<hf_domain::setup::value::ConfigValue, AllowlistError> {
    let decoded = match backend {
        Backend::Codex | Backend::Vibe => port.decode_toml(raw),
        _ => port.decode_jsonc(if raw.is_empty() { "{}" } else { raw }),
    };
    decoded.map_err(AllowlistError)
}

pub fn read(port: &dyn AllowlistPort, backend: Backend) -> Result<Allowlist, AllowlistError> {
    let path = config_path(port, backend)?;
    let answer = |supported, entries, detail: String| Allowlist {
        backend: backend.name(),
        supported,
        config_path: path.clone(),
        entries,
        detail,
    };
    if let Some(reason) = unsupported(port, backend)? {
        return Ok(answer(false, Vec::new(), reason.to_owned()));
    }
    let data = decode(port, backend, &read_raw(port, &path)?)?;
    let found = entries(backend, &data).map_err(AllowlistError)?;
    let detail = [backend.detail_prefix(), GLOBAL_DETAIL].concat();
    Ok(answer(true, found, detail))
}
