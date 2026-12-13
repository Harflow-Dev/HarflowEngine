//! Google Antigravity: `~/.gemini/config/mcp_config.json`, plain JSON with `mcpServers`.
use super::{
    context::{Availability, Ctx, Fault, cli_availability},
    port::FileRead,
};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    pypath::pathlib_join,
    value::ConfigValue,
};

const CLIENT: ClientId = ClientId::Antigravity;

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(cli_availability(ctx, "agy"))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let path = pathlib_join(&ctx.home()?, ".gemini/config/mcp_config.json");
    let raw = match ctx.port.read_file(&path) {
        FileRead::Missing => return Ok(Inspection::absent(CLIENT, format!("no config at {path}"))),
        FileRead::Failed(exc) => {
            return Ok(Inspection::failed(
                CLIENT,
                format!("{path} could not be read ({exc})"),
            ));
        }
        FileRead::NotUtf8(exc) => return Err(exc),
        FileRead::Text(text) => hf_domain::setup::pystr::universal_newlines(&text),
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
        None | Some(ConfigValue::Null) => {
            return Ok(Inspection::absent(
                CLIENT,
                format!("read {path} (no 'mcpServers' object)"),
            ));
        }
        Some(ConfigValue::Object(map)) => map,
        Some(_) => {
            return Ok(Inspection::failed(
                CLIENT,
                format!("'mcpServers' in {path} is not a JSON object"),
            ));
        }
    };
    Ok(match servers.get(SERVER_KEY) {
        None => Inspection::absent(CLIENT, format!("read {path}")),
        Some(entry) => entry_inspection(CLIENT, entry, &path),
    })
}
