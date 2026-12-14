//! The rows Mistral Vibe reports. Its `mcp add` neither overwrites nor refuses: an identical entry
//! is skipped at exit 0 and a differing one fails at exit 2, so an add is only trusted when it
//! says so, and an existing entry is replaced by remove-then-add. An untrusted observation is
//! `unknown` at every step and no destructive step follows it.
use super::{
    cli_client::{
        CliKind, Observed, vibe_says_added, vibe_says_already_configured, vibe_says_name_conflict,
        vibe_says_not_configured, vibe_says_removed,
    },
    cli_result::{TIMEOUT, remove_row, unknown},
    outcome::{ClientResult, Status},
};

const KIND: CliKind = CliKind::Vibe;

/// What the first `add` leads to.
pub enum FirstAdd {
    Done(ClientResult),
    /// The entry already exists: clear it and add again.
    Replace,
}

fn row(status: Status, detail: String, steps: Vec<String>) -> ClientResult {
    ClientResult::new(KIND.client(), status, detail).with_steps(steps)
}

fn why(observed: &Observed) -> Vec<String> {
    match observed {
        Observed::Untrusted(why) => Vec::from([why.clone()]),
        _ => Vec::new(),
    }
}

/// Judges the first `mcp add`; `steps` is that one command.
pub fn first_add(steps: Vec<String>, added: &Observed) -> FirstAdd {
    let done = FirstAdd::Done;
    match added {
        Observed::Untrusted(_) => done(
            unknown(
                KIND,
                "add command ran but its outcome could not be confirmed; the config may have changed"
                    .to_owned(),
                steps,
            )
            .with_diagnostics(why(added)),
        ),
        Observed::TimedOut => done(unknown(
            KIND,
            [TIMEOUT, "; the config may have changed"].concat(),
            steps,
        )),
        _ if !added.ok() && vibe_says_name_conflict(added) => FirstAdd::Replace,
        _ if !added.ok() => done(
            row(
                Status::Failed,
                ["add command failed (exit ", &added.exit_text(), ")"].concat(),
                steps,
            )
            .with_diagnostics(added.tail_lines()),
        ),
        _ if vibe_says_added(added) => done(row(
            Status::Applied,
            ["add command succeeded (", KIND.hint(), ")"].concat(),
            steps,
        )),
        _ if vibe_says_already_configured(added) => FirstAdd::Replace,
        _ => done(
            unknown(
                KIND,
                "add exited 0 but did not report a recognised confirmation; the config may have changed"
                    .to_owned(),
                steps,
            )
            .with_diagnostics(added.tail_lines()),
        ),
    }
}

/// What follows the removal inside the replacement.
pub enum Replacement {
    /// The old entry is gone: `true` when vibe said it removed it, `false` when it said none was
    /// configured.
    Proceed {
        removed: bool,
    },
    Stop(ClientResult),
}

/// Judges the `mcp remove` of the replacement; `steps` are the first add and the remove.
pub fn after_remove(steps: Vec<String>, restore: &str, removed: &Observed) -> Replacement {
    let if_gone = ["if it is gone, restore it with: ", restore].concat();
    let stop = |status, detail: String, before: Vec<String>, after: Vec<String>| {
        let diagnostics = [before, Vec::from([if_gone.clone()]), after].concat();
        Replacement::Stop(row(status, detail, steps.clone()).with_diagnostics(diagnostics))
    };
    match removed {
        Observed::Untrusted(_) | Observed::TimedOut => {
            let how = match removed {
                Observed::TimedOut => "timed out",
                _ => "could not be confirmed",
            };
            let detail = [
                "an entry already existed; removing it ",
                how,
                ", so it may or may not still be there",
            ]
            .concat();
            stop(Status::Unknown, detail, Vec::new(), why(removed))
        }
        _ if !removed.ok() => stop(
            Status::Failed,
            [
                "an entry already existed and could not be removed (exit ",
                &removed.exit_text(),
                "); no replacement was attempted, so assume harflow_mcp may no longer be registered with vibe",
            ]
            .concat(),
            removed.tail_lines(),
            Vec::new(),
        ),
        _ if vibe_says_removed(removed) => Replacement::Proceed { removed: true },
        _ if vibe_says_not_configured(removed) => Replacement::Proceed { removed: false },
        _ => stop(
            Status::Unknown,
            "clearing the existing entry exited 0 but did not report a recognised confirmation; the replacement was not attempted, so assume harflow_mcp may no longer be registered with vibe"
                .to_owned(),
            removed.tail_lines(),
            Vec::new(),
        ),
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
        "no entry was found to remove"
    };
    let nothing = ["if nothing is registered, run: ", restore].concat();
    let assume = " \u{2014} assume harflow_mcp is NOT registered with vibe";
    let doubtful = |detail: String, mut diagnostics: Vec<String>| {
        diagnostics.insert(0, nothing.clone());
        row(Status::Unknown, detail, steps.clone()).with_diagnostics(diagnostics)
    };
    match readded {
        Observed::Untrusted(_) => doubtful(
            [
                gone,
                " and the replacement could not be confirmed",
                assume,
                " until confirmed otherwise",
            ]
            .concat(),
            why(readded),
        ),
        Observed::TimedOut => doubtful(
            [
                gone,
                " and the replacement timed out",
                assume,
                " until confirmed otherwise",
            ]
            .concat(),
            Vec::new(),
        ),
        _ if !readded.ok() => {
            let mut diagnostics = Vec::from([["restore it with: ", restore].concat()]);
            diagnostics.extend(readded.tail_lines());
            row(
                Status::Failed,
                [
                    gone,
                    " and the replacement failed (exit ",
                    &readded.exit_text(),
                    ")",
                    assume,
                ]
                .concat(),
                steps,
            )
            .with_diagnostics(diagnostics)
        }
        _ if vibe_says_added(readded) => row(
            Status::Applied,
            [gone, "; add command succeeded (", KIND.hint(), ")"].concat(),
            steps,
        ),
        _ => doubtful(
            [
                gone,
                " and the replacement exited 0 but did not report a recognised confirmation",
                assume,
                " until confirmed otherwise",
            ]
            .concat(),
            readded.tail_lines(),
        ),
    }
}

/// The outcome of `vibe mcp remove` for uninstall, with the backup note beneath every outcome.
pub fn removal(steps: Vec<String>, removed: &Observed, kept: Vec<String>) -> ClientResult {
    let mut result = remove_row(KIND, steps, removed);
    result.diagnostics.extend(kept);
    result
}
