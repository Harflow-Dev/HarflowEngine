//! Mistral Vibe: `[[mcp_servers]]` in `$VIBE_HOME/config.toml` or `~/.vibe/config.toml`.
use super::{
    context::{Availability, Ctx, Fault, cli_availability},
    port::FileRead,
};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    pypath::{cli_relative, pathlib_join},
    value::ConfigValue,
};

const CLIENT: ClientId = ClientId::Vibe;

pub(super) fn config_path(ctx: &Ctx) -> Result<String, Fault> {
    let home = ctx.home()?;
    let base = match ctx.env("VIBE_HOME")?.filter(|value| !value.is_empty()) {
        Some(dir) => cli_relative(&dir, &home),
        None => pathlib_join(&home, ".vibe"),
    };
    Ok(pathlib_join(&base, "config.toml"))
}

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(cli_availability(ctx, "vibe"))
}

/// The entries named `harflow`, or the error text that explains why they cannot be listed.
fn matching_entries<'a>(
    config: &'a ConfigValue,
    path: &str,
) -> Result<Vec<&'a ConfigValue>, String> {
    let nameless = || format!("'mcp_servers' in {path} has an entry with no name");
    let servers = match config.get("mcp_servers") {
        None => &[][..],
        Some(ConfigValue::Array(items)) => items,
        Some(_) => return Err(format!("'mcp_servers' in {path} is not an array")),
    };
    let named: Option<Vec<(&str, &ConfigValue)>> = servers
        .iter()
        .map(|entry| {
            entry
                .get("name")
                .and_then(ConfigValue::as_text)
                .map(|name| (name, entry))
        })
        .collect();
    let named = named.ok_or_else(nameless)?;
    Ok(named
        .into_iter()
        .filter(|(name, _)| *name == SERVER_KEY)
        .map(|(_, entry)| entry)
        .collect())
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let path = config_path(ctx)?;
    let parse_failure = |exc: String| {
        Ok(Inspection::failed(
            CLIENT,
            format!("{path} could not be parsed ({exc})"),
        ))
    };
    let raw = match ctx.port.read_file(&path) {
        FileRead::Missing => return Ok(Inspection::absent(CLIENT, format!("no config at {path}"))),
        FileRead::Failed(exc) => return Err(exc),
        FileRead::NotUtf8(exc) => return parse_failure(exc),
        FileRead::Text(text) => text,
    };
    let config = match ctx.port.decode_toml(&raw) {
        Ok(config) => config,
        Err(exc) => return parse_failure(exc),
    };
    let matching = match matching_entries(&config, &path) {
        Ok(matching) => matching,
        Err(error) => return Ok(Inspection::failed(CLIENT, error)),
    };
    let rows: Vec<Inspection> = matching
        .iter()
        .map(|entry| entry_inspection(CLIENT, entry, &path))
        .collect();
    let Some(first) = rows.first() else {
        return Ok(Inspection::absent(CLIENT, format!("read {path}")));
    };
    let differ = rows
        .iter()
        .any(|row| (&row.argv, &row.path_env) != (&first.argv, &first.path_env));
    if differ {
        let notes = vec![
            format!("read {path}"),
            format!("{} differing entries named `{SERVER_KEY}`", rows.len()),
        ];
        return Ok(Inspection::new(CLIENT, Some(true)).with_notes(notes));
    }
    Ok(first.clone())
}
