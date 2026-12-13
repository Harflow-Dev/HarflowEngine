//! The verified caller: which recorded task is the process that is registering, decided from
//! the process's own ancestry, never from the environment alone.
//!
//! Every related task counts. One whose identity cannot be confirmed alive or dead refuses
//! the whole decision, even next to a valid match. The registering process itself is
//! excluded from the candidates, the nearest-match order and the ancestry bound, and the
//! init anchor is never part of the chain.
use super::{CallerSnapshot, Liveness, RegisterFailure};
use hf_domain::{
    ctl::{
        caller::{IdentityVerdict, is_candidate},
        task_rows::TaskRecord,
    },
    process::ProcessIdentity,
    task_read::TaskId,
};

pub const ANCESTORS_MAX: usize = 100;
pub const RELATED_MAX: usize = 100;

/// `HARFLOW_TASK_ID` and `HARFLOW_ROOT_TASK_ID`, each only when non-empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    pub task: Option<String>,
    pub root: bool,
}
impl Hints {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Self {
        Self {
            task: env("HARFLOW_TASK_ID").filter(|value| !value.is_empty()),
            root: env("HARFLOW_ROOT_TASK_ID").is_some_and(|value| !value.is_empty()),
        }
    }
}

/// A related task confirmed alive. `rank` is its distance up the caller's ancestry (0 is the
/// nearest ancestor); `None` for a task related only by session, which no Rust record is
/// (`pgid` is not stored), so only a synthetic input carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judged {
    pub task: TaskId,
    pub process: ProcessIdentity,
    pub rank: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Judgement {
    pub alive: Vec<Judged>,
    /// A related identity could not be confirmed alive or dead.
    pub unknown: bool,
}
impl Judgement {
    /// The nearest ancestral match, for the generic gate.
    pub fn nearest(&self) -> Option<&Judged> {
        self.alive
            .iter()
            .filter(|found| found.rank.is_some())
            .min_by_key(|found| found.rank)
    }
}

/// Judges every related task of `chain` (the caller first, then its non-init ancestors).
pub fn judge(
    snapshot: &dyn CallerSnapshot,
    chain: &[ProcessIdentity],
    live: &dyn Liveness,
) -> Result<Judgement, RegisterFailure> {
    let Some((own, ancestors)) = chain.split_first() else {
        return Err(RegisterFailure::artifact("Caller ancestry is unavailable"));
    };
    if ancestors.len() > ANCESTORS_MAX {
        return Err(RegisterFailure::artifact(
            "Caller ancestry exceeds authority bounds",
        ));
    }
    let pids: Vec<u32> = ancestors.iter().map(ProcessIdentity::pid).collect();
    let rows = snapshot.related(&pids, RELATED_MAX)?;
    if rows.len() > RELATED_MAX {
        return Err(RegisterFailure::artifact(
            "More than 100 related caller identities require reconciliation",
        ));
    }
    let mut judgement = Judgement::default();
    for row in rows.iter().filter(|row| row.process.pid != own.pid()) {
        match live.verdict(&row.process) {
            IdentityVerdict::Dead => {}
            IdentityVerdict::Undecidable => judgement.unknown = true,
            IdentityVerdict::Alive => {
                let rank = ancestors
                    .iter()
                    .position(|link| link.pid() == row.process.pid);
                match (rank, &row.process.start) {
                    (Some(rank), Some(process)) if &ancestors[rank] == process => {
                        judgement.alive.push(Judged {
                            task: row.task.clone(),
                            process: process.clone(),
                            rank: Some(rank),
                        });
                    }
                    _ => judgement.unknown = true,
                }
            }
        }
    }
    Ok(judgement)
}

/// The single winner, `None` when no task is related, or a refusal.
pub fn select(judged: &Judgement, hints: &Hints) -> Result<Option<Judged>, RegisterFailure> {
    if judged.unknown {
        return Err(RegisterFailure::artifact("Caller identity is unavailable"));
    }
    let mut matches = judged.alive.clone();
    if let Some(nearest) = matches.iter().filter_map(|found| found.rank).min() {
        // A session-only rival cannot be disambiguated by ancestry.
        if matches.iter().any(|found| found.rank.is_none()) {
            return Err(RegisterFailure::artifact(
                "Caller task identity is ambiguous",
            ));
        }
        matches.retain(|found| found.rank == Some(nearest));
    }
    let named = hints.task.as_deref();
    if matches.len() > 1
        || named.is_some_and(|hint| {
            matches.len() != 1
                || matches
                    .first()
                    .is_none_or(|found| found.task.as_str() != hint)
        })
    {
        return Err(RegisterFailure::artifact(
            "Caller task identity is ambiguous or unverifiable",
        ));
    }
    if matches.is_empty() {
        return if hints.root {
            Err(RegisterFailure::artifact(
                "Caller task identity is unverifiable",
            ))
        } else {
            Ok(None)
        };
    }
    Ok(matches.pop())
}

/// The selected task read again: same identity, not observed-terminal, alive.
pub fn requalify(
    snapshot: &dyn CallerSnapshot,
    live: &dyn Liveness,
    selected: &Judged,
) -> Result<TaskRecord, RegisterFailure> {
    let changed = || RegisterFailure::artifact("Caller task identity changed or is unavailable");
    let record = snapshot.record(&selected.task)?.ok_or_else(changed)?;
    let process = record.process.as_ref().ok_or_else(changed)?;
    if process.start.as_ref() != Some(&selected.process)
        || !is_candidate(&record.facts.status, record.facts.exit_code)
        || live.verdict(process) != IdentityVerdict::Alive
    {
        return Err(changed());
    }
    Ok(record)
}
