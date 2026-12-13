//! Codex: asked through `codex mcp list --json`, because its config is TOML it owns.
use super::{
    context::{Availability, Ctx, Fault, cli_availability},
    port::{RunOutcome, RunRequest},
};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::{Inspection, entry_inspection},
    pystr, shlex,
    value::ConfigValue,
};

const CLIENT: ClientId = ClientId::Codex;
const TIMEOUT_SECONDS: u64 = 60;

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(cli_availability(ctx, "codex"))
}

/// What `codex mcp list --json` produced: its standard output, or the text of the row error.
enum Listed {
    Stdout(String),
    Error(String),
}

fn decode(bytes: &[u8]) -> Result<String, Fault> {
    String::from_utf8(bytes.to_vec()).map_err(|_| pystr::utf8_error_text(bytes).unwrap_or_default())
}

/// A failure of the run itself is an error row; undecodable output is a fault of the inspection.
fn listed(outcome: &RunOutcome, where_: &str) -> Result<Listed, Fault> {
    let failed = |exit: Option<i32>, output: &str| {
        let code = exit.map_or_else(|| "None".to_owned(), |code| code.to_string());
        Listed::Error(format!(
            "`{where_}` failed (exit {code}): {}",
            pystr::tail(output)
        ))
    };
    if let Some(launch) = &outcome.launch_error {
        return Ok(failed(None, launch));
    }
    if outcome.timed_out {
        let cleanup = outcome
            .cleanup_error
            .as_ref()
            .map_or_else(String::new, |text| format!(" (cleanup failed: {text})"));
        return Ok(Listed::Error(format!("`{where_}` timed out{cleanup}")));
    }
    if let Some(cleanup) = &outcome.cleanup_error {
        return Ok(Listed::Error(format!(
            "`{where_}` could not be cleaned up: {cleanup}"
        )));
    }
    if let Some(error) = &outcome.capture_error {
        return Ok(Listed::Error(format!(
            "`{where_}` output could not be read: {error}"
        )));
    }
    if outcome.capture_incomplete {
        return Ok(Listed::Error(format!("`{where_}` output did not finish")));
    }
    if outcome.overflow {
        return Ok(Listed::Error(format!(
            "`{where_}` printed more than 1 MiB of output"
        )));
    }
    let (stdout, stderr) = (decode(&outcome.stdout)?, decode(&outcome.stderr)?);
    if outcome.exit != Some(0) {
        return Ok(failed(outcome.exit, &format!("{stdout}{stderr}")));
    }
    Ok(Listed::Stdout(stdout))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let request = RunRequest {
        argv: ["codex", "mcp", "list", "--json"]
            .map(str::to_owned)
            .to_vec(),
        cwd: Some(ctx.home()?),
        stdin_null: true,
        timeout_seconds: TIMEOUT_SECONDS,
    };
    let where_ = shlex::join(&request.argv);
    Ok(match listed(&ctx.port.run(&request), &where_)? {
        Listed::Error(error) => Inspection::failed(CLIENT, error),
        Listed::Stdout(stdout) => read_entries(ctx, &where_, &stdout),
    })
}

fn read_entries(ctx: &Ctx, where_: &str, stdout: &str) -> Inspection {
    let entries = match ctx.port.decode_json(stdout) {
        Ok(ConfigValue::Array(entries)) => entries,
        Ok(_) => {
            return Inspection::failed(CLIENT, format!("`{where_}` did not print a JSON array"));
        }
        Err(exc) => {
            return Inspection::failed(CLIENT, format!("`{where_}` did not print JSON ({exc})"));
        }
    };
    let named: Option<Vec<(&str, &ConfigValue)>> = entries
        .iter()
        .map(|entry| {
            entry
                .get("name")
                .and_then(ConfigValue::as_text)
                .map(|name| (name, entry))
        })
        .collect();
    let Some(named) = named else {
        return Inspection::failed(CLIENT, format!("`{where_}` listed an entry with no name"));
    };
    let Some((_, matched)) = named.iter().find(|(name, _)| *name == SERVER_KEY) else {
        return Inspection::absent(CLIENT, format!("read {where_}"));
    };
    let transport = matched.get("transport");
    if let Some(kind) = transport.and_then(|t| t.get("type"))
        && !matches!(kind, ConfigValue::Null)
        && kind.as_text() != Some("stdio")
    {
        let notes = vec![
            format!("read {where_}"),
            format!("registered with a {} transport", kind.py_str()),
        ];
        return Inspection::new(CLIENT, Some(true)).with_notes(notes);
    }
    match transport {
        Some(transport) => entry_inspection(CLIENT, transport, where_),
        None => entry_inspection(CLIENT, &ConfigValue::Null, where_),
    }
}
