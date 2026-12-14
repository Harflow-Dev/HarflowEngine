//! The install, dry-run and uninstall use cases: per-client effects run in selection order, each
//! client's fault stays its own row, and nothing is rolled back.
use super::{
    cli_flow,
    context::{Availability, Ctx, Fault},
    cursor, desktop,
    port::SetupPort,
    status::{availability, registration},
};
use hf_domain::setup::{
    cli_client::CliKind,
    client::ClientId,
    outcome::{ClientResult, Status},
    path_env::DEPENDENCY_BINARIES,
    pystr::first_line,
};

/// The server and the `PATH` it launches with, as every client is asked to record them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub command: String,
    pub path_env: String,
}

/// What a client run needs to be told apart from another: who was named, and what to preview.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub selected: &'a [ClientId],
    pub named: &'a [ClientId],
    pub desktop_config: Option<&'a str>,
    pub dry_run: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallReport {
    pub registration: Registration,
    pub results: Vec<ClientResult>,
    /// The server lives in a virtualenv, which breaks when it is removed.
    pub ephemeral: bool,
    /// Agent CLIs whose backends are unusable because they are not on `PATH`.
    pub absent_clis: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallReport {
    pub results: Vec<ClientResult>,
}

pub const MISSING_SERVER: &str = "`harflow-server` is not on PATH. Install it first:\n  uv tool install . --force --no-cache\nthen re-run this command.";

/// The mutation gate: the refusal when the environment marks a Harflow worker. It is blanket
/// (any marker variable refuses) and never confirms a live parent, so a marked environment never
/// passes. No store is read or created.
pub fn mutation_gate(port: &dyn SetupPort) -> Option<String> {
    crate::worker_marker::refusal(&|name| port.env_bytes(name))
}

/// Availability with the "asking broke" case kept apart from "not installed".
fn availability_of(ctx: &Ctx, client: ClientId) -> (Availability, bool) {
    match availability(ctx, client) {
        Ok(found) => (found, false),
        Err(fault) => (Availability::no(first_line(&fault)), true),
    }
}

fn row(client: ClientId, outcome: Result<ClientResult, Fault>) -> ClientResult {
    outcome.unwrap_or_else(|fault| ClientResult::failed(client, first_line(&fault)))
}

fn unavailable_row(
    client: ClientId,
    found: &Availability,
    errored: bool,
    named: bool,
) -> ClientResult {
    let status = if named || errored {
        Status::Failed
    } else {
        Status::Skipped
    };
    let reason = found
        .reason
        .clone()
        .unwrap_or_else(|| "unavailable".to_owned());
    ClientResult::new(client, status, reason)
}

fn preview(
    ctx: &Ctx,
    client: ClientId,
    registration: &Registration,
) -> Result<ClientResult, Fault> {
    match client {
        ClientId::ClaudeDesktop => desktop::preview(ctx, registration),
        ClientId::Cursor => cursor::preview(ctx, registration),
        ClientId::ClaudeCode => Ok(cli_flow::preview(CliKind::ClaudeCode, registration)),
        ClientId::Codex => Ok(cli_flow::preview(CliKind::Codex, registration)),
        ClientId::Opencode => Ok(cli_flow::preview(CliKind::Opencode, registration)),
        ClientId::Vibe => Ok(cli_flow::preview(CliKind::Vibe, registration)),
        ClientId::Antigravity => Ok(cli_flow::preview(CliKind::Antigravity, registration)),
    }
}

fn apply(ctx: &Ctx, client: ClientId, registration: &Registration) -> Result<ClientResult, Fault> {
    match client {
        ClientId::ClaudeDesktop => desktop::apply(ctx, registration),
        ClientId::Cursor => cursor::apply(ctx, registration),
        ClientId::ClaudeCode => cli_flow::apply(ctx, CliKind::ClaudeCode, registration),
        ClientId::Codex => cli_flow::apply(ctx, CliKind::Codex, registration),
        ClientId::Opencode => cli_flow::apply(ctx, CliKind::Opencode, registration),
        ClientId::Vibe => cli_flow::apply(ctx, CliKind::Vibe, registration),
        ClientId::Antigravity => cli_flow::apply(ctx, CliKind::Antigravity, registration),
    }
}

fn remove(ctx: &Ctx, client: ClientId) -> Result<ClientResult, Fault> {
    match client {
        ClientId::ClaudeDesktop => desktop::remove(ctx),
        ClientId::Cursor => cursor::remove(ctx),
        ClientId::ClaudeCode => cli_flow::remove(ctx, CliKind::ClaudeCode),
        ClientId::Codex => cli_flow::remove(ctx, CliKind::Codex),
        ClientId::Opencode => cli_flow::remove(ctx, CliKind::Opencode),
        ClientId::Vibe => cli_flow::remove(ctx, CliKind::Vibe),
        ClientId::Antigravity => cli_flow::remove(ctx, CliKind::Antigravity),
    }
}

/// A preview never fails for an absent client: it says what it would do and notes the absence.
fn register_one(
    ctx: &Ctx,
    client: ClientId,
    registration: &Registration,
    request: &Request,
) -> ClientResult {
    let (found, errored) = availability_of(ctx, client);
    if request.dry_run {
        let mut result = row(client, preview(ctx, client, registration));
        if result.status == Status::Previewed && !found.available {
            let reason = found.reason.unwrap_or_else(|| "None".to_owned());
            result.diagnostics.push(format!("note: {reason}"));
        }
        return result;
    }
    if !found.available {
        return unavailable_row(client, &found, errored, request.named.contains(&client));
    }
    row(client, apply(ctx, client, registration))
}

/// `Path(server).parts` holds a virtualenv directory.
fn is_ephemeral(server: &str) -> bool {
    server
        .split('/')
        .any(|part| part == ".venv" || part == "site-packages")
}

/// Registers the server with each selected client, or previews doing so.
pub fn install(port: &dyn SetupPort, request: &Request) -> Result<InstallReport, String> {
    let Some((command, path_env)) = registration(port)? else {
        return Err(MISSING_SERVER.to_owned());
    };
    let registration = Registration { command, path_env };
    let ctx = Ctx {
        port,
        desktop_config: request.desktop_config,
    };
    let results = request
        .selected
        .iter()
        .map(|client| register_one(&ctx, *client, &registration, request))
        .collect();
    let absent_clis = DEPENDENCY_BINARIES
        .iter()
        .filter(|name| **name != "git" && port.which(name).is_none())
        .map(|name| (*name).to_owned())
        .collect();
    Ok(InstallReport {
        ephemeral: is_ephemeral(&registration.command),
        registration,
        results,
        absent_clis,
    })
}

/// Removes the server from each selected client. It needs no server binary.
pub fn uninstall(port: &dyn SetupPort, request: &Request) -> UninstallReport {
    let ctx = Ctx {
        port,
        desktop_config: request.desktop_config,
    };
    let results = request
        .selected
        .iter()
        .map(|client| {
            let (found, errored) = availability_of(&ctx, *client);
            if found.available {
                return row(*client, remove(&ctx, *client));
            }
            unavailable_row(*client, &found, errored, request.named.contains(client))
        })
        .collect();
    UninstallReport { results }
}
