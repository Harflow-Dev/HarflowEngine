//! Codex user settings file, read for observation only.
use hf_domain::mcp_allowlist::backend::Backend;
use nix::libc::{O_CLOEXEC, O_NOCTTY, O_NONBLOCK};
use std::{
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const CONFIG_LIMIT: u64 = 1024 * 1024;

/// The text of Codex's `config.toml` in the folder the child environment names, with `\n` line ends.
/// Any problem gives `None`: Python also treats an unusable file as naming no roots.
pub fn read_codex_config(environment: &[(OsString, OsString)]) -> Option<String> {
    let location = Backend::Codex.location();
    // Codex itself treats an empty CODEX_HOME as unset.
    let codex_home = unique_value(environment, location.var?)?.filter(|value| !value.is_empty());
    let home = unique_value(environment, "HOME")?;
    let folder = match codex_home {
        Some(value) => PathBuf::from(value),
        None => Path::new(home?).join(location.home_rel),
    };
    if !folder.is_absolute() {
        return None;
    }

    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK | O_NOCTTY | O_CLOEXEC)
        .open(folder.join(location.file))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// `None` when the variable is listed twice, `Some(None)` when it is absent.
fn unique_value<'a>(
    environment: &'a [(OsString, OsString)],
    name: &str,
) -> Option<Option<&'a OsStr>> {
    let mut values = environment
        .iter()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.as_os_str());
    let value = values.next();
    values.next().is_none().then_some(value)
}
