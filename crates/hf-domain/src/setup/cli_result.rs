//! The rows the CLI clients report for one finished command or a sequence of them: the shared
//! judge for `mcp add`, the removal outcomes, and Claude Code's remove-then-add replacement.
//!
//! An untrusted observation (a command whose output or end cannot be relied on) is never read
//! for confirmations: it is `unknown` at every step, and no destructive step follows it.
use super::{
    cli_client::{
        CliKind, Observed, antigravity_says_not_found, antigravity_says_removed,
        claude_says_not_found, codex_says_not_found, codex_says_removed, vibe_says_not_configured,
        vibe_says_removed,
    },
    outcome::{ClientResult, Status},
    shlex,
};

pub(super) const TIMEOUT: &str = "timed out after 60s";
pub(super) const UNRECOGNISED: &str = "remove exited 0 but did not report a recognised outcome; the entry may or may not still be there";

/// `would run: ...`, which never fails and runs nothing.
pub fn preview(kind: CliKind, add: &[String]) -> ClientResult {
    let line = shlex::join(add);
    ClientResult::new(
        kind.client(),
        Status::Previewed,
        ["would run: ", &line].concat(),
    )
    .with_steps(Vec::from([line]))
}

pub(super) fn unknown(kind: CliKind, detail: String, steps: Vec<String>) -> ClientResult {
    ClientResult::new(kind.client(), Status::Unknown, detail).with_steps(steps)
}

/// The shared judge for one `mcp add`: its steps are the one command.
pub fn judge_add(kind: CliKind, steps: Vec<String>, added: &Observed) -> ClientResult {
    let row = |status, detail: String| ClientResult::new(kind.client(), status, detail);
    let row = match added {
        Observed::Untrusted(why) => row(
            Status::Unknown,
            "add command ran but its outcome could not be confirmed; the config may have changed"
                .to_owned(),
        )
        .with_diagnostics(Vec::from([why.clone()])),
        Observed::TimedOut => row(
            Status::Unknown,
            [TIMEOUT, "; the config may have changed"].concat(),
        ),
        _ if added.ok() => row(
            Status::Applied,
            ["add command succeeded (", kind.hint(), ")"].concat(),
        ),
        _ => row(
            Status::Failed,
            ["add command failed (exit ", &added.exit_text(), ")"].concat(),
        )
        .with_diagnostics(added.tail_lines()),
    };
    row.with_steps(steps)
}

/// A removal that did not finish cleanly.
pub(super) fn removal_unsure(
    kind: CliKind,
    removed: &Observed,
    steps: &[String],
) -> Option<ClientResult> {
    let detail = match removed {
        Observed::TimedOut => {
            [TIMEOUT, "; the entry may or may not still be there"].concat()
        }
        Observed::Untrusted(_) => "remove command ran but its outcome could not be confirmed; the entry may or may not still be there".to_owned(),
        Observed::Exit { .. } => return None,
    };
    let why = match removed {
        Observed::Untrusted(why) => Vec::from([why.clone()]),
        _ => Vec::new(),
    };
    Some(unknown(kind, detail, steps.to_vec()).with_diagnostics(why))
}

/// opencode has no `mcp remove`: it names the files to edit instead, and changes nothing.
pub fn opencode_removal(files: &[String]) -> ClientResult {
    let client = CliKind::Opencode.client();
    if files.is_empty() {
        return ClientResult::new(client, Status::NotInstalled, "nothing registered");
    }
    ClientResult::new(
        client,
        Status::Skipped,
        [
            "opencode has no `mcp remove`; remove `mcp.harflow` manually from ",
            &files.join(", "),
        ]
        .concat(),
    )
}

/// The outcome of one `mcp remove`, for uninstall.
pub fn remove_row(kind: CliKind, steps: Vec<String>, removed: &Observed) -> ClientResult {
    if let Some(row) = removal_unsure(kind, removed, &steps) {
        return row;
    }
    let verdict = match kind {
        CliKind::ClaudeCode => claude_verdict(removed),
        CliKind::Codex => codex_verdict(removed),
        CliKind::Antigravity => antigravity_verdict(removed),
        CliKind::Vibe => vibe_verdict(removed),
        CliKind::Opencode => Verdict::Failed,
    };
    let client = kind.client();
    let tail = removed.tail_lines();
    let row = match verdict {
        Verdict::Removed => ClientResult::new(
            client,
            Status::Removed,
            ["remove command succeeded (", kind.hint(), ")"].concat(),
        ),
        Verdict::Absent(detail) => ClientResult::new(client, Status::NotInstalled, detail),
        Verdict::Unrecognised => {
            ClientResult::new(client, Status::Unknown, UNRECOGNISED).with_diagnostics(tail)
        }
        Verdict::Failed => ClientResult::new(
            client,
            Status::Failed,
            ["remove command failed (exit ", &removed.exit_text(), ")"].concat(),
        )
        .with_diagnostics(tail),
    };
    row.with_steps(steps)
}

enum Verdict {
    Removed,
    Absent(&'static str),
    Unrecognised,
    Failed,
}

fn claude_verdict(removed: &Observed) -> Verdict {
    if removed.ok() {
        Verdict::Removed
    } else if claude_says_not_found(removed) {
        Verdict::Absent("nothing registered at user scope")
    } else {
        Verdict::Failed
    }
}

fn codex_verdict(removed: &Observed) -> Verdict {
    if !removed.ok() {
        Verdict::Failed
    } else if codex_says_removed(removed) {
        Verdict::Removed
    } else if codex_says_not_found(removed) {
        Verdict::Absent("nothing registered")
    } else {
        Verdict::Unrecognised
    }
}

fn vibe_verdict(removed: &Observed) -> Verdict {
    if !removed.ok() {
        Verdict::Failed
    } else if vibe_says_removed(removed) {
        Verdict::Removed
    } else if vibe_says_not_configured(removed) {
        Verdict::Absent("nothing registered")
    } else {
        Verdict::Unrecognised
    }
}

fn antigravity_verdict(removed: &Observed) -> Verdict {
    if removed.ok() {
        if antigravity_says_removed(removed) {
            Verdict::Removed
        } else {
            Verdict::Unrecognised
        }
    } else if antigravity_says_not_found(removed) {
        Verdict::Absent("nothing registered")
    } else {
        Verdict::Failed
    }
}

/// What follows the removal inside Claude Code's replacement.
pub enum Replacement {
    /// The old entry is gone (`removed`) or was reported absent: add it again.
    Proceed {
        removed: bool,
    },
    Stop(ClientResult),
}

/// Judges the `mcp remove` of the replacement; `steps` are the first add and the remove.
pub fn after_remove(steps: Vec<String>, restore: &str, removed: &Observed) -> Replacement {
    let row =
        |status, detail: String| ClientResult::new(CliKind::ClaudeCode.client(), status, detail);
    let if_gone = ["if it is gone, restore it with: ", restore].concat();
    match removed {
        Observed::TimedOut | Observed::Untrusted(_) => {
            let how = match removed {
                Observed::TimedOut => "timed out",
                _ => "could not be confirmed",
            };
            let mut diagnostics = Vec::from([if_gone]);
            if let Observed::Untrusted(why) = removed {
                diagnostics.push(why.clone());
            }
            Replacement::Stop(
                row(
                    Status::Unknown,
                    [
                        "an entry already existed; removing it ",
                        how,
                        ", so it may or may not still be there",
                    ]
                    .concat(),
                )
                .with_steps(steps)
                .with_diagnostics(diagnostics),
            )
        }
        _ if !removed.ok() && !claude_says_not_found(removed) => Replacement::Stop(
            row(
                Status::Failed,
                [
                    "an entry already existed and could not be removed (exit ",
                    &removed.exit_text(),
                    "); no replacement was attempted",
                ]
                .concat(),
            )
            .with_steps(steps)
            .with_diagnostics(removed.tail_lines()),
        ),
        _ => Replacement::Proceed {
            removed: removed.ok(),
        },
    }
}

/// Judges the second `mcp add`; `steps` are all three commands.
pub fn after_readd(
    steps: Vec<String>,
    restore: &str,
    removed: bool,
    readded: &Observed,
) -> ClientResult {
    let gone = if removed {
        "the previous entry was removed"
    } else {
        "the reported entry was already gone"
    };
    let kind = CliKind::ClaudeCode;
    let nothing = ["if nothing is registered, run: ", restore].concat();
    match readded {
        Observed::Untrusted(why) => unknown(
            kind,
            [gone, " and the replacement could not be confirmed, so it may or may not have been written"].concat(),
            steps,
        )
        .with_diagnostics(Vec::from([nothing, why.clone()])),
        Observed::TimedOut => unknown(
            kind,
            [gone, " and the replacement timed out, so it may or may not have been written"].concat(),
            steps,
        )
        .with_diagnostics(Vec::from([nothing])),
        _ if readded.ok() => {
            let what = if removed { "replaced the existing entry" } else { gone };
            ClientResult::new(
                kind.client(),
                Status::Applied,
                [what, "; add command succeeded (", kind.hint(), ")"].concat(),
            )
            .with_steps(steps)
        }
        _ => {
            let mut diagnostics = Vec::from([["restore it with: ", restore].concat()]);
            diagnostics.extend(readded.tail_lines());
            ClientResult::failed(
                kind.client(),
                [
                    gone,
                    " and the replacement failed (exit ",
                    &readded.exit_text(),
                    ") \u{2014} assume harflow_mcp is NOT registered with Claude Code",
                ]
                .concat(),
            )
            .with_steps(steps)
            .with_diagnostics(diagnostics)
        }
    }
}
