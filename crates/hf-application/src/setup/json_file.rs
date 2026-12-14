//! Editing a JSON config file the way the desktop app and Cursor clients do: read, merge or
//! remove one entry, refuse a concurrent edit, back up, then replace atomically.
use super::context::{Ctx, Fault};
use super::desktop::load_ordered;
use super::port::CopyOutcome;
use hf_domain::{
    setup::{
        client::{ClientId, SERVER_KEY},
        config_edit::{
            BACKUP_ATTEMPTS, backup_candidate, merge_entry, server_entry, without_entry,
        },
        outcome::{ClientResult, Status},
    },
    workflow::json::{Json, JsonObject},
};

/// What an edit does to the entry.
pub(super) enum Change<'a> {
    Merge { command: &'a str, path_env: &'a str },
    Remove,
}

/// An edit either wrote the file or stopped with a row of its own.
pub(super) enum Step {
    Written { backup: Option<String> },
    Stop(ClientResult),
}

const QUIT_HINT: &str = "Quit the Claude desktop app and try again.";

fn changed_row(client: ClientId, path: &str) -> ClientResult {
    let row = ClientResult::failed(
        client,
        format!("{path} changed while it was being edited — nothing was written"),
    );
    match client {
        ClientId::ClaudeDesktop => row.with_diagnostics(Vec::from([QUIT_HINT.to_owned()])),
        _ => row,
    }
}

/// `back_up`: copies an existing config aside, never overwriting a backup.
pub(super) fn back_up(ctx: &Ctx, path: &str) -> Result<Option<String>, Fault> {
    if !ctx.port.path_exists(path)? {
        return Ok(None);
    }
    let stamp = ctx.port.backup_stamp();
    for attempt in 0..BACKUP_ATTEMPTS {
        let candidate = backup_candidate(path, &stamp, attempt);
        match ctx.port.copy_exclusive(path, &candidate) {
            CopyOutcome::Done => return Ok(Some(candidate)),
            CopyOutcome::Exists => {}
            CopyOutcome::Failed(text) => return Err(text),
        }
    }
    Err(format!(
        "could not find an unused backup name beside {path}"
    ))
}

fn write_config(ctx: &Ctx, path: &str, config: &JsonObject) -> Result<(), Fault> {
    let body = [
        ctx.port.render_json(&Json::Object(config.clone())),
        "\n".to_owned(),
    ]
    .concat();
    ctx.port.write_atomic(path, body.as_bytes())
}

/// The config after a merge, for a preview.
pub(super) fn merged(
    ctx: &Ctx,
    path: &str,
    command: &str,
    path_env: &str,
) -> Result<JsonObject, Fault> {
    merge_entry(
        &load_ordered(ctx, path)?,
        SERVER_KEY,
        server_entry(command, path_env),
    )
}

pub(super) fn edit(
    ctx: &Ctx,
    client: ClientId,
    path: &str,
    change: &Change,
) -> Result<Step, Fault> {
    let before = ctx.read_optional(path)?;
    let config = load_ordered(ctx, path)?;
    let updated = match change {
        Change::Merge { command, path_env } => {
            merge_entry(&config, SERVER_KEY, server_entry(command, path_env))?
        }
        Change::Remove => match without_entry(&config, SERVER_KEY)? {
            Some(updated) => updated,
            None => {
                let detail = format!("no {SERVER_KEY} entry in {path}");
                return Ok(Step::Stop(ClientResult::new(
                    client,
                    Status::NotInstalled,
                    detail,
                )));
            }
        },
    };
    if ctx.read_optional(path)? != before {
        return Ok(Step::Stop(changed_row(client, path)));
    }
    let backup = back_up(ctx, path)?;
    write_config(ctx, path, &updated)?;
    Ok(Step::Written { backup })
}

pub(super) fn backup_note(backup: Option<&str>) -> Vec<String> {
    backup
        .map(|made| format!("backed up previous config to {made}"))
        .into_iter()
        .collect()
}

/// The row for a finished edit: `wrote` after a merge, `removed` after a removal.
pub(super) fn written_row(
    client: ClientId,
    path: &str,
    backup: Option<&str>,
    change: &Change,
) -> ClientResult {
    let (status, detail) = match change {
        Change::Merge { .. } => (Status::Applied, format!("wrote {path}")),
        Change::Remove => (Status::Removed, format!("removed {SERVER_KEY} from {path}")),
    };
    ClientResult::new(client, status, detail).with_diagnostics(backup_note(backup))
}

/// `preview`: what a merge would write, shown as the lines of the resulting document.
pub(super) fn preview_at(
    ctx: &Ctx,
    client: ClientId,
    path: &str,
    registration: &super::install::Registration,
) -> Result<ClientResult, Fault> {
    let config = merged(ctx, path, &registration.command, &registration.path_env)?;
    let text = ctx.port.render_json(&Json::Object(config));
    let lines = text.split('\n').map(str::to_owned).collect();
    Ok(
        ClientResult::new(client, Status::Previewed, format!("would write {path}"))
            .with_diagnostics(lines),
    )
}

/// `apply` for a client that is only a file: merge, back up, write.
pub(super) fn apply_at(
    ctx: &Ctx,
    client: ClientId,
    path: &str,
    registration: &super::install::Registration,
) -> Result<ClientResult, Fault> {
    let change = Change::Merge {
        command: &registration.command,
        path_env: &registration.path_env,
    };
    Ok(match edit(ctx, client, path, &change)? {
        Step::Stop(row) => row,
        Step::Written { backup } => written_row(client, path, backup.as_deref(), &change),
    })
}

pub(super) fn remove_at(ctx: &Ctx, client: ClientId, path: &str) -> Result<ClientResult, Fault> {
    Ok(match edit(ctx, client, path, &Change::Remove)? {
        Step::Stop(row) => row,
        Step::Written { backup } => written_row(client, path, backup.as_deref(), &Change::Remove),
    })
}
