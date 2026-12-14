//! Mistral Vibe: registered by `vibe mcp add`, replaced by remove-then-add when the entry already
//! exists, and removed by `vibe mcp remove` after the config is backed up. Only the removal of an
//! uninstall backs up; the replacement inside an install does not.
use super::{
    cli_flow::or_restore,
    cli_run::run_cli,
    context::{Ctx, Fault},
    install::Registration,
    json_file::back_up,
    vibe::config_path,
};
use hf_domain::setup::{
    cli_client::CliKind,
    outcome::ClientResult,
    shlex,
    vibe_result::{self, FirstAdd, Replacement},
};

const KIND: CliKind = CliKind::Vibe;

pub(super) fn apply(ctx: &Ctx, registration: &Registration) -> Result<ClientResult, Fault> {
    let add = KIND.add_argv(&registration.command, &registration.path_env);
    let added = run_cli(ctx, &add)?;
    let steps = vec![shlex::join(&add)];
    match vibe_result::first_add(steps.clone(), &added.observed()) {
        FirstAdd::Done(row) => Ok(row),
        FirstAdd::Replace => replace(ctx, &add, steps),
    }
}

/// The first `add` reported the entry already exists: remove it and add it again. A run whose
/// output cannot be decoded after a destructive step fails the row with the restore command.
fn replace(ctx: &Ctx, add: &[String], first: Vec<String>) -> Result<ClientResult, Fault> {
    let restore = shlex::join(add);
    let argv = KIND.remove_argv();
    let mut steps = first;
    steps.push(shlex::join(&argv));
    let line = format!("if it is gone, restore it with: {restore}");
    let removed = match or_restore(KIND, run_cli(ctx, &argv), &line) {
        Ok(run) => run.observed(),
        Err(row) => return Ok(row),
    };
    let existed = match vibe_result::after_remove(steps.clone(), &restore, &removed) {
        Replacement::Stop(row) => return Ok(row),
        Replacement::Proceed { removed } => removed,
    };
    steps.push(shlex::join(add));
    let line = format!("restore it with: {restore}");
    let readded = match or_restore(KIND, run_cli(ctx, add), &line) {
        Ok(run) => run.observed(),
        Err(row) => return Ok(row),
    };
    Ok(vibe_result::after_readd(steps, &restore, existed, &readded))
}

/// Backs the config up first (only when it exists; a failed backup fails the row before vibe is
/// run), then removes. Decoding failures escape before the backup note is attached.
pub(super) fn remove(ctx: &Ctx) -> Result<ClientResult, Fault> {
    let path = config_path(ctx)?;
    let kept: Vec<String> = back_up(ctx, &path)?
        .map(|backup| {
            format!("backed up {path} to {backup} first (vibe mcp remove strips comments)")
        })
        .into_iter()
        .collect();
    let argv = KIND.remove_argv();
    let removed = run_cli(ctx, &argv)?;
    Ok(vibe_result::removal(
        vec![shlex::join(&argv)],
        &removed.observed(),
        kept,
    ))
}
