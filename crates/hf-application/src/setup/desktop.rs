//! The Claude desktop app and Cursor share one config shape: a JSON object with `mcpServers`.
use super::context::{Availability, Ctx, Fault};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    pypath::pathlib_join,
    pystr,
    value::ConfigValue,
};

/// Why the desktop config location cannot be named.
pub(super) enum PathFault {
    /// The platform has no known location: an ordinary "unavailable" reason.
    Unsupported(String),
    Failed(Fault),
}

const MANUAL_HINT: &str = "no known Claude desktop config location for platform";

/// A symlinked config has its target read, as Python does.
pub(super) fn follow_symlink(ctx: &Ctx, path: String) -> Result<String, Fault> {
    if ctx.port.is_symlink(&path) {
        ctx.port.realpath(&path)
    } else {
        Ok(path)
    }
}

pub(super) fn config_path(ctx: &Ctx) -> Result<String, PathFault> {
    let path = match ctx.desktop_config {
        Some(path) => path.to_owned(),
        None => default_path(ctx)?,
    };
    follow_symlink(ctx, path).map_err(PathFault::Failed)
}

fn default_path(ctx: &Ctx) -> Result<String, PathFault> {
    let home = ctx.home().map_err(PathFault::Failed)?;
    match ctx.port.platform().as_str() {
        "darwin" => Ok(pathlib_join(
            &home,
            "Library/Application Support/Claude/claude_desktop_config.json",
        )),
        platform if platform.starts_with("linux") => Ok(pathlib_join(
            &home,
            ".config/Claude/claude_desktop_config.json",
        )),
        other => Err(PathFault::Unsupported(format!(
            "{MANUAL_HINT} {}.",
            hf_domain::ctl::text::py_repr(other)
        ))),
    }
}

/// `load_config`: a missing or blank file is an empty object; anything unreadable is refused.
fn load_config(ctx: &Ctx, path: &str) -> Result<ConfigValue, Fault> {
    let Some(raw) = ctx.read_optional(path)? else {
        return Ok(ConfigValue::Object(Default::default()));
    };
    if pystr::strip(&raw).is_empty() {
        return Ok(ConfigValue::Object(Default::default()));
    }
    let config = ctx.port.decode_json(&raw).map_err(|exc| {
        format!(
            "{path} is not valid JSON ({exc}). Refusing to overwrite it — fix or move it first."
        )
    })?;
    match config {
        ConfigValue::Object(_) => Ok(config),
        _ => Err(format!(
            "{path} does not contain a JSON object. Refusing to overwrite it."
        )),
    }
}

/// Reads `path` and reports the `harflow` entry in its `mcpServers`.
pub(super) fn inspect_at(ctx: &Ctx, client: ClientId, path: &str) -> Result<Inspection, Fault> {
    let config = load_config(ctx, path)?;
    let servers = match config.get("mcpServers") {
        None | Some(ConfigValue::Null) => None,
        Some(ConfigValue::Object(map)) => Some(map),
        Some(_) => {
            return Err(
                "existing 'mcpServers' is not a JSON object. Refusing to touch it.".to_owned(),
            );
        }
    };
    Ok(match servers.and_then(|map| map.get(SERVER_KEY)) {
        None => Inspection::absent(client, format!("read {path}")),
        Some(entry) => entry_inspection(client, entry, path),
    })
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let path = config_path(ctx).map_err(|fault| match fault {
        PathFault::Unsupported(reason) | PathFault::Failed(reason) => reason,
    })?;
    inspect_at(ctx, ClientId::ClaudeDesktop, &path)
}

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    match config_path(ctx) {
        Ok(_) => Ok(Availability::yes()),
        Err(PathFault::Unsupported(reason)) => Ok(Availability::no(reason)),
        Err(PathFault::Failed(fault)) => Err(fault),
    }
}
