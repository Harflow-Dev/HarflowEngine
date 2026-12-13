//! The status use case: the expected registration and one inspection per selected client.
use super::{
    antigravity, claude_code, codex,
    context::{Availability, Ctx, Fault},
    cursor, desktop, opencode,
    port::SetupPort,
    vibe,
};
use hf_domain::setup::{
    client::{ClientId, SERVER_COMMAND},
    inspection::Inspection,
    path_env::{DEPENDENCY_BINARIES, expected_path_env},
    pypath::abspath,
    pystr::first_line,
};

/// What a status run found. `server_path` is `None` when `harflow-server` is not on `PATH`.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusReport {
    pub server_path: Option<String>,
    pub path_env: Option<String>,
    pub inspections: Vec<Inspection>,
}

pub(super) fn availability(ctx: &Ctx, client: ClientId) -> Result<Availability, Fault> {
    match client {
        ClientId::ClaudeDesktop => desktop::availability(ctx),
        ClientId::ClaudeCode => claude_code::availability(ctx),
        ClientId::Codex => codex::availability(ctx),
        ClientId::Opencode => opencode::availability(ctx),
        ClientId::Vibe => vibe::availability(ctx),
        ClientId::Antigravity => antigravity::availability(ctx),
        ClientId::Cursor => cursor::availability(ctx),
    }
}

fn inspect(ctx: &Ctx, client: ClientId) -> Result<Inspection, Fault> {
    match client {
        ClientId::ClaudeDesktop => desktop::inspect(ctx),
        ClientId::ClaudeCode => claude_code::inspect(ctx),
        ClientId::Codex => codex::inspect(ctx),
        ClientId::Opencode => opencode::inspect(ctx),
        ClientId::Vibe => vibe::inspect(ctx),
        ClientId::Antigravity => antigravity::inspect(ctx),
        ClientId::Cursor => cursor::inspect(ctx),
    }
}

/// An unavailable client is not inspected: "not checked" must not read as a comparison. A fault
/// while asking is an error row, never an absence.
fn inspect_one(ctx: &Ctx, client: ClientId) -> Inspection {
    let available = match availability(ctx, client) {
        Ok(available) => available,
        Err(fault) => {
            let mut row = Inspection::failed(client, first_line(&fault));
            row.available = false;
            return row;
        }
    };
    if !available.available {
        let mut row = Inspection::new(client, None);
        row.available = false;
        row.notes = vec![available.reason.unwrap_or_else(|| "unavailable".to_owned())];
        return row;
    }
    inspect(ctx, client).unwrap_or_else(|fault| Inspection::failed(client, first_line(&fault)))
}

fn current_dir(port: &dyn SetupPort) -> Result<String, String> {
    port.current_dir()
        .ok_or_else(|| "[Errno 2] No such file or directory".to_owned())
}

/// What install would register now: the absolute server path and the `PATH` it would carry.
pub(super) fn registration(port: &dyn SetupPort) -> Result<Option<(String, String)>, String> {
    let Some(found) = port.which(SERVER_COMMAND) else {
        return Ok(None);
    };
    let cwd = if found.starts_with('/') {
        String::from("/")
    } else {
        current_dir(port)?
    };
    let server = abspath(&cwd, &found);
    let dependencies: Vec<Option<String>> = DEPENDENCY_BINARIES
        .iter()
        .map(|name| port.which(name))
        .collect();
    let cwd = if dependencies
        .iter()
        .flatten()
        .any(|path| !path.starts_with('/'))
    {
        current_dir(port)?
    } else {
        cwd
    };
    Ok(Some((
        server.clone(),
        expected_path_env(&server, &cwd, &dependencies),
    )))
}

/// One inspection per selected client, in selection order.
pub fn inspect_all(
    port: &dyn SetupPort,
    selected: &[ClientId],
    desktop_config: Option<&str>,
) -> Vec<Inspection> {
    let ctx = Ctx {
        port,
        desktop_config,
    };
    selected
        .iter()
        .map(|client| inspect_one(&ctx, *client))
        .collect()
}

/// Inspects `selected` without changing anything. `desktop_config` replaces the desktop app's path.
pub fn status(
    port: &dyn SetupPort,
    selected: &[ClientId],
    desktop_config: Option<&str>,
) -> Result<StatusReport, String> {
    let registered = registration(port)?;
    let inspections = inspect_all(port, selected, desktop_config);
    let (server_path, path_env) = registered.unzip();
    Ok(StatusReport {
        server_path,
        path_env,
        inspections,
    })
}
