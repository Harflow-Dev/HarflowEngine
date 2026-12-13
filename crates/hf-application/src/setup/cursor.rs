//! Cursor: `~/.cursor/mcp.json`, available only when `cursor-agent` or `agent` is Cursor's own CLI.
use super::{
    cli_run::run_cli,
    context::{Availability, Ctx, Fault},
    desktop,
    install::Registration,
    json_file::{self, Change, Step},
    port::RunRequest,
};
use hf_domain::setup::{
    client::{ClientId, SERVER_KEY},
    inspection::Inspection,
    outcome::{ClientResult, Status},
    pypath::pathlib_join,
    pystr,
};

const NOT_FOUND: &str =
    "Cursor Agent CLI was not found (`cursor-agent` or `agent` with a Cursor version line)";
const TIMEOUT_SECONDS: u64 = 15;

/// `^\d{4}\.\d{2}\.\d{2}-[0-9a-f]+$`, with ASCII digits.
fn is_version_line(line: &str) -> bool {
    let Some((date, hash)) = line.split_once('-') else {
        return false;
    };
    let parts: Vec<&str> = date.split('.').collect();
    let shape = [4, 2, 2];
    parts.len() == 3
        && parts
            .iter()
            .zip(shape)
            .all(|(part, width)| part.len() == width && part.bytes().all(|b| b.is_ascii_digit()))
        && !hash.is_empty()
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `version_line`: whether `path --version` prints Cursor's version. A launch failure, a timeout
/// and an overflowing stream read as "not Cursor"; undecodable output, a failed cleanup and an
/// unfinished or unreadable capture are faults (an errored availability).
fn prints_cursor_version(ctx: &Ctx, path: &str) -> Result<bool, Fault> {
    let request = RunRequest {
        argv: vec![path.to_owned(), "--version".to_owned()],
        cwd: None,
        stdin_null: false,
        timeout_seconds: TIMEOUT_SECONDS,
    };
    let outcome = ctx.port.run(&request);
    if outcome.launch_error.is_some() {
        return Ok(false);
    }
    // A probe whose cleanup or capture failed cannot be judged: an error, not "not Cursor".
    if let Some(text) = outcome
        .cleanup_error
        .as_ref()
        .or(outcome.capture_error.as_ref())
    {
        return Err(text.clone());
    }
    if outcome.timed_out || outcome.overflow {
        return Ok(false);
    }
    if outcome.capture_incomplete {
        return Err("the version output did not finish".to_owned());
    }
    for bytes in [&outcome.stdout, &outcome.stderr] {
        if let Some(fault) = pystr::utf8_error_text(bytes) {
            return Err(fault);
        }
    }
    Ok(is_version_line(&pystr::first_line(
        &String::from_utf8_lossy(&outcome.stdout),
    )))
}

/// `find_executable`: the first of `cursor-agent` and `agent` on `PATH` that prints Cursor's
/// version. Each call probes again, as Python does.
fn find_executable(ctx: &Ctx) -> Result<Option<String>, Fault> {
    for name in ["cursor-agent", "agent"] {
        if let Some(path) = ctx.port.which(name).filter(|path| !path.is_empty())
            && prints_cursor_version(ctx, &path)?
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    Ok(match find_executable(ctx)? {
        Some(_) => Availability::yes(),
        None => Availability::no(NOT_FOUND),
    })
}

fn config_path(ctx: &Ctx) -> Result<String, Fault> {
    desktop::follow_symlink(ctx, pathlib_join(&ctx.home()?, ".cursor/mcp.json"))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    desktop::inspect_at(ctx, ClientId::Cursor, &config_path(ctx)?)
}

pub(super) fn preview(ctx: &Ctx, registration: &Registration) -> Result<ClientResult, Fault> {
    json_file::preview_at(ctx, ClientId::Cursor, &config_path(ctx)?, registration)
}

pub(super) fn remove(ctx: &Ctx) -> Result<ClientResult, Fault> {
    json_file::remove_at(ctx, ClientId::Cursor, &config_path(ctx)?)
}

/// Writes the file, then approves the server with `mcp enable` from the home directory. A failed
/// approval keeps the written file.
pub(super) fn apply(ctx: &Ctx, registration: &Registration) -> Result<ClientResult, Fault> {
    let Some(binary) = find_executable(ctx)? else {
        return Ok(ClientResult::failed(
            ClientId::Cursor,
            "Cursor Agent CLI was not found; nothing was written",
        ));
    };
    let path = config_path(ctx)?;
    let change = Change::Merge {
        command: &registration.command,
        path_env: &registration.path_env,
    };
    let backup = match json_file::edit(ctx, ClientId::Cursor, &path, &change)? {
        Step::Stop(row) => return Ok(row),
        Step::Written { backup } => backup,
    };
    let argv = [binary, "mcp".into(), "enable".into(), SERVER_KEY.into()];
    let enabled = run_cli(ctx, &argv)?;
    let mut row = json_file::written_row(ClientId::Cursor, &path, backup.as_deref(), &change);
    if !enabled.ok() {
        row.status = Status::Failed;
        row.detail = format!("{}, but enabling the server failed", row.detail);
        row.diagnostics.push(enabled.tail());
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::is_version_line;

    #[test]
    fn version_line_shape() {
        assert!(is_version_line("2026.10.22-27dcf5f"));
        assert!(!is_version_line("2026.10.22-"));
        assert!(!is_version_line("2026.1.22-ab"));
        assert!(!is_version_line("2026.10.22-AB"));
        assert!(!is_version_line("v2026.10.22-ab"));
    }
}
