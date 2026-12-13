//! Claude Code: the top-level `mcpServers` of `$CLAUDE_CONFIG_DIR/.claude.json` or `~/.claude.json`.
use super::context::{Availability, Ctx, Fault, cli_availability};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    pypath::{cli_relative, pathlib_join},
    value::ConfigValue,
};

const CLIENT: ClientId = ClientId::ClaudeCode;

fn config_path(ctx: &Ctx) -> Result<String, Fault> {
    let home = ctx.home()?;
    Ok(
        match ctx
            .env("CLAUDE_CONFIG_DIR")?
            .filter(|value| !value.is_empty())
        {
            Some(dir) => pathlib_join(&cli_relative(&dir, &home), ".claude.json"),
            None => pathlib_join(&home, ".claude.json"),
        },
    )
}

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(cli_availability(ctx, "claude"))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let path = config_path(ctx)?;
    let Some(raw) = ctx.read_optional(&path)? else {
        return Ok(Inspection::absent(CLIENT, format!("no config at {path}")));
    };
    let config = match ctx.port.decode_json(&raw) {
        Ok(config) => config,
        Err(exc) => {
            return Ok(Inspection::failed(
                CLIENT,
                format!("{path} is not valid JSON ({exc})"),
            ));
        }
    };
    if config.as_object().is_none() {
        return Ok(Inspection::failed(
            CLIENT,
            format!("{path} does not contain a JSON object"),
        ));
    }
    let servers = match config.get("mcpServers") {
        None | Some(ConfigValue::Null) => None,
        Some(ConfigValue::Object(map)) => Some(map),
        Some(_) => {
            return Ok(Inspection::failed(
                CLIENT,
                format!("'mcpServers' in {path} is not a JSON object"),
            ));
        }
    };
    Ok(match servers.and_then(|map| map.get(SERVER_KEY)) {
        None => Inspection::absent(CLIENT, format!("read {path}")),
        Some(entry) => entry_inspection(CLIENT, entry, &path),
    })
}
