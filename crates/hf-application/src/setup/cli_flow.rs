//! Claude Code, Codex and Antigravity: registered by running each client's own `mcp add`, and
//! removed with its `mcp remove`. Claude Code's `add` refuses an existing entry, so it is
//! replaced by remove-then-add, with the command that restores it kept in every doubtful row.
use super::{
    cli_run::{CliRun, run_cli},
    context::{Ctx, Fault},
    install::Registration,
};
use hf_domain::setup::{
    cli_client::{CliKind, claude_says_already_exists},
    cli_result::{self, Replacement},
    outcome::ClientResult,
    pystr, shlex,
};

fn add_argv(kind: CliKind, registration: &Registration) -> Vec<String> {
    kind.add_argv(&registration.command, &registration.path_env)
}

pub(super) fn preview(kind: CliKind, registration: &Registration) -> ClientResult {
    cli_result::preview(kind, &add_argv(kind, registration))
}

pub(super) fn apply(
    ctx: &Ctx,
    kind: CliKind,
    registration: &Registration,
) -> Result<ClientResult, Fault> {
    let add = add_argv(kind, registration);
    let added = run_cli(ctx, &add)?;
    let steps = vec![shlex::join(&add)];
    if kind == CliKind::ClaudeCode && claude_says_already_exists(&added.observed()) {
        return replace(ctx, &add, steps);
    }
    Ok(cli_result::judge_add(kind, steps, &added.observed()))
}

pub(super) fn remove(ctx: &Ctx, kind: CliKind) -> Result<ClientResult, Fault> {
    let argv = kind.remove_argv();
    let removed = run_cli(ctx, &argv)?;
    Ok(cli_result::remove_row(
        kind,
        vec![shlex::join(&argv)],
        &removed.observed(),
    ))
}

/// A run whose output cannot be decoded raises in Python, which makes the whole row `failed` with
/// the decode text. After a destructive step this adds the restore line, which Python does not.
fn or_restore(run: Result<CliRun, Fault>, restore_line: &str) -> Result<CliRun, ClientResult> {
    run.map_err(|fault| {
        ClientResult::failed(CliKind::ClaudeCode.client(), pystr::first_line(&fault))
            .with_diagnostics(vec![restore_line.to_owned()])
    })
}

/// The first `add` reported the entry already exists: remove it and add it again.
fn replace(ctx: &Ctx, add: &[String], first: Vec<String>) -> Result<ClientResult, Fault> {
    let kind = CliKind::ClaudeCode;
    let restore = shlex::join(add);
    let argv = kind.remove_argv();
    let mut steps = first;
    steps.push(shlex::join(&argv));
    let removed = match or_restore(
        run_cli(ctx, &argv),
        &format!("if it is gone, restore it with: {restore}"),
    ) {
        Ok(run) => run.observed(),
        Err(row) => return Ok(row),
    };
    let existed = match cli_result::after_remove(steps.clone(), &restore, &removed) {
        Replacement::Stop(row) => return Ok(row),
        Replacement::Proceed { removed } => removed,
    };
    steps.push(shlex::join(add));
    let readded = match or_restore(run_cli(ctx, add), &format!("restore it with: {restore}")) {
        Ok(run) => run.observed(),
        Err(row) => return Ok(row),
    };
    Ok(cli_result::after_readd(steps, &restore, existed, &readded))
}
