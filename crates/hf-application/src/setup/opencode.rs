//! opencode: `mcp.harflow` in `config.json`, `opencode.json` and `opencode.jsonc` of its config directory.
use super::context::{Availability, Ctx, Fault, cli_availability};
use hf_domain::setup::{
    cli_result::opencode_removal,
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, display_command},
    outcome::ClientResult,
    pypath::{pathlib, pathlib_join},
    value::ConfigValue,
};

const CLIENT: ClientId = ClientId::Opencode;
const CANDIDATES: [&str; 3] = ["config.json", "opencode.json", "opencode.jsonc"];

/// What an entry launches: its argument list and the `PATH` it sets.
type Launch = (Option<Vec<String>>, Option<String>);

/// The files that were read and the entries found in them.
type Found = (Vec<String>, Vec<(String, Launch)>);

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(cli_availability(ctx, "opencode"))
}

/// `$XDG_CONFIG_HOME/opencode` when that is absolute, else `~/.config/opencode`.
fn config_dir(ctx: &Ctx) -> Result<String, Fault> {
    let base = match ctx
        .env("XDG_CONFIG_HOME")?
        .filter(|xdg| xdg.starts_with('/'))
    {
        Some(xdg) => pathlib(&xdg),
        None => pathlib_join(&ctx.home()?, ".config"),
    };
    Ok(pathlib_join(&base, "opencode"))
}

fn launch(entry: &ConfigValue) -> Launch {
    let local = match entry.get("type") {
        None => true,
        Some(value) => value.as_text() == Some("local"),
    };
    if entry.as_object().is_none() || !local {
        return (None, None);
    }
    let argv = match entry.get("command") {
        Some(ConfigValue::Array(parts)) if !parts.is_empty() => parts
            .iter()
            .map(|part| part.as_text().map(str::to_owned))
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let path_env = entry
        .get("environment")
        .and_then(|environment| environment.get("PATH"))
        .and_then(ConfigValue::as_text)
        .map(str::to_owned);
    (argv, path_env)
}

/// The files that exist and the entries they carry, or the fault of one that cannot be read.
fn entries(ctx: &Ctx, directory: &str) -> Result<Found, Fault> {
    let (mut read, mut found) = (Vec::new(), Vec::new());
    for name in CANDIDATES {
        let path = pathlib_join(directory, name);
        let Some(raw) = ctx.read_optional(&path)? else {
            continue;
        };
        read.push(path.clone());
        if hf_domain::setup::pystr::strip(&raw).is_empty() {
            continue;
        }
        let config = ctx
            .port
            .decode_jsonc(&raw)
            .map_err(|exc| format!("{path} could not be parsed ({exc})"))?;
        if config.as_object().is_none() {
            return Err(format!("{path} does not contain a JSON object"));
        }
        let servers = match config.get("mcp") {
            None | Some(ConfigValue::Null) => None,
            Some(ConfigValue::Object(map)) => Some(map),
            Some(_) => return Err(format!("'mcp' in {path} is not a JSON object")),
        };
        if let Some(entry) = servers.and_then(|map| map.get(SERVER_KEY)) {
            found.push((path, launch(entry)));
        }
    }
    Ok((read, found))
}

/// opencode has no `mcp remove`: this reads the candidate files and names the ones to edit. It
/// never runs `opencode`, and a file that cannot be read or parsed is a failed row.
pub(super) fn remove(ctx: &Ctx) -> Result<ClientResult, Fault> {
    let (_, found) = entries(ctx, &config_dir(ctx)?)?;
    let files: Vec<String> = found.into_iter().map(|(path, _)| path).collect();
    Ok(opencode_removal(&files))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let directory = config_dir(ctx)?;
    let (read, found) = entries(ctx, &directory)?;
    if found.is_empty() {
        let place = if read.is_empty() {
            format!("no config in {directory}")
        } else {
            read.join(", ")
        };
        return Ok(Inspection::absent(CLIENT, format!("read {place}")));
    }
    let mut notes: Vec<String> = found
        .iter()
        .map(|(path, _)| format!("entry in {path}"))
        .collect();
    let first = &found[0].1;
    if found.iter().any(|(_, launch)| launch != first) {
        notes.push("the entries differ between files".to_owned());
        return Ok(Inspection::new(CLIENT, Some(true)).with_notes(notes));
    }
    let (argv, path_env) = first.clone();
    Ok(Inspection {
        command: display_command(argv.as_deref()),
        path_env,
        notes,
        argv,
        ..Inspection::new(CLIENT, Some(true))
    })
}
