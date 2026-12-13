//! Cursor: `~/.cursor/mcp.json`, available only when `cursor-agent` or `agent` is Cursor's own CLI.
use super::{
    context::{Availability, Ctx, Fault},
    desktop,
    port::RunRequest,
};
use hf_domain::setup::{client::ClientId, inspection::Inspection, pypath::pathlib_join, pystr};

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

pub(super) fn availability(ctx: &Ctx) -> Result<Availability, Fault> {
    for name in ["cursor-agent", "agent"] {
        if let Some(path) = ctx.port.which(name).filter(|path| !path.is_empty())
            && prints_cursor_version(ctx, &path)?
        {
            return Ok(Availability::yes());
        }
    }
    Ok(Availability::no(NOT_FOUND))
}

pub(super) fn inspect(ctx: &Ctx) -> Result<Inspection, Fault> {
    let path = desktop::follow_symlink(ctx, pathlib_join(&ctx.home()?, ".cursor/mcp.json"))?;
    desktop::inspect_at(ctx, ClientId::Cursor, &path)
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
