//! The Claude desktop app and Cursor share one config shape: a JSON object with `mcpServers`.
use super::{
    context::{Availability, Ctx, Fault},
    install::Registration,
    json_file,
};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    outcome::ClientResult,
    pypath::pathlib_join,
    pystr,
    value::ConfigValue,
};
use hf_domain::workflow::json::{Json, JsonObject};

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

/// `load_config` over the text already read: a missing or blank file is an empty object;
/// anything unparsable or not an object is refused.
fn parse_text(ctx: &Ctx, path: &str, raw: Option<&str>) -> Result<ConfigValue, Fault> {
    let Some(raw) = raw.filter(|text| !pystr::strip(text).is_empty()) else {
        return Ok(ConfigValue::Object(Default::default()));
    };
    let config = ctx.port.decode_json(raw).map_err(|exc| {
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

fn load_config(ctx: &Ctx, path: &str) -> Result<ConfigValue, Fault> {
    parse_text(ctx, path, ctx.read_optional(path)?.as_deref())
}

/// `load_config` for an edit: the same checks and texts, with member order and big integers kept.
pub(super) fn load_ordered(ctx: &Ctx, path: &str) -> Result<JsonObject, Fault> {
    let raw = ctx.read_optional(path)?;
    parse_text(ctx, path, raw.as_deref())?;
    let Some(text) = raw.filter(|text| !pystr::strip(text).is_empty()) else {
        return Ok(JsonObject::new());
    };
    match ctx.port.decode_json_ordered(&text) {
        Ok(Json::Object(config)) => Ok(config),
        Ok(_) => Err(format!(
            "{path} does not contain a JSON object. Refusing to overwrite it."
        )),
        Err(exc) => Err(format!(
            "{path} is not valid JSON ({exc}). Refusing to overwrite it — fix or move it first."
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

fn resolved(ctx: &Ctx) -> Result<String, Fault> {
    config_path(ctx).map_err(|fault| match fault {
        PathFault::Unsupported(reason) | PathFault::Failed(reason) => reason,
    })
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    inspect_at(ctx, ClientId::ClaudeDesktop, &resolved(ctx)?)
}

pub(super) fn preview(ctx: &Ctx, registration: &Registration) -> Result<ClientResult, Fault> {
    json_file::preview_at(ctx, ClientId::ClaudeDesktop, &resolved(ctx)?, registration)
}

pub(super) fn apply(ctx: &Ctx, registration: &Registration) -> Result<ClientResult, Fault> {
    json_file::apply_at(ctx, ClientId::ClaudeDesktop, &resolved(ctx)?, registration)
}

pub(super) fn remove(ctx: &Ctx) -> Result<ClientResult, Fault> {
    json_file::remove_at(ctx, ClientId::ClaudeDesktop, &resolved(ctx)?)
}

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    match config_path(ctx) {
        Ok(_) => Ok(Availability::yes()),
        Err(PathFault::Unsupported(reason)) => Ok(Availability::no(reason)),
        Err(PathFault::Failed(fault)) => Err(fault),
    }
}
