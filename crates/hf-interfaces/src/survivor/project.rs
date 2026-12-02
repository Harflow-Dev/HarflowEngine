//! Terminal-aware reporting projection. Every report states its coverage reasons; a bound
//! task whose evidence cannot be used yields a zero-observation report, never an invented
//! or historical one, and "none" is unrepresentable.
use super::{
    Report,
    archive::{Archive, decode},
    chain::{identity, sample},
};
use hf_domain::{
    process::ProcessIdentity,
    survivor::{AttributionBasis, CoverageReason, ReportingBinding, SurvivorSample},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const REPORT_LIMIT: usize = 24_000;

/// The report of one task binding, or `None` when no report applies: no binding, a running
/// task whose owner recorded nothing yet, or no usable clock. `terminal` is the status the
/// caller observed (the task status, or the cancel reply's own status).
pub fn project_binding(
    binding: &ReportingBinding,
    terminal: bool,
    observe: impl FnMut(u32) -> Option<SurvivorSample>,
    now: impl Fn() -> Option<u64>,
) -> Option<Report> {
    // The clock is read after the refresh observations, so none is later than the boundary.
    let clock = || now().filter(|at| *at > 0);
    let context = match binding {
        ReportingBinding::Absent => return None,
        ReportingBinding::Damaged => {
            return Some(zero(
                None,
                None,
                &[CoverageReason::BindingUnavailable],
                clock()?,
            ));
        }
        ReportingBinding::Bound(context) => context,
    };
    let (root, generation) = (&context.child, context.attempt.as_str());
    let unavailable = || {
        let mut reasons = vec![CoverageReason::EvidenceUnavailable];
        if terminal {
            reasons.push(CoverageReason::RootExitedUnattributable);
        }
        Some(zero(Some(root), Some(generation), &reasons, clock()?))
    };
    let Some(bytes) = &context.evidence else {
        return if terminal {
            Some(unrecorded(root, generation, clock()?))
        } else {
            None
        };
    };
    let archive = decode(bytes).filter(|a| &a.root == root && a.generation == generation);
    match archive {
        Some(archive) => archive_report(archive, terminal, observe, &clock).or_else(unavailable),
        None => unavailable(),
    }
}

/// Projects one stored archive of a running task at the clock reading `now`.
pub fn project(
    bytes: &[u8],
    observe: impl FnMut(u32) -> Option<SurvivorSample>,
    now: impl Fn() -> Option<u64>,
) -> Option<Report> {
    archive_report(decode(bytes)?, false, observe, &now)
}

fn report(
    root: Option<&ProcessIdentity>,
    generation: Option<&str>,
    at: u64,
    reasons: &BTreeSet<CoverageReason>,
) -> Value {
    let mut codes: Vec<&str> = reasons.iter().map(|reason| reason.code()).collect();
    codes.sort_unstable();
    json!({"root":root.map(identity),"generation":generation,"at":at,"sequence":at,
        "method":"sampled_ancestry","atomic":false,"inventory":"unknown","state":"unknown",
        "truncated":false,"nodes":[],"items":[],"coverage_reasons":codes,"final_scan":null})
}

/// A report with no observation: state and inventory unknown, no items or nodes.
fn zero(
    root: Option<&ProcessIdentity>,
    generation: Option<&str>,
    reasons: &[CoverageReason],
    at: u64,
) -> Report {
    report(root, generation, at, &reasons.iter().copied().collect())
}

/// A terminal task with a binding and no stored archive: the owner never recorded evidence.
fn unrecorded(root: &ProcessIdentity, generation: &str, at: u64) -> Report {
    zero(
        Some(root),
        Some(generation),
        &[
            CoverageReason::FinalScanNotRecorded,
            CoverageReason::RootExitedUnattributable,
            CoverageReason::SamplingInterval,
        ],
        at,
    )
}

fn archive_report(
    archive: Archive,
    terminal: bool,
    mut observe: impl FnMut(u32) -> Option<SurvivorSample>,
    now: &impl Fn() -> Option<u64>,
) -> Option<Report> {
    let refreshed: Vec<_> = archive
        .items
        .iter()
        .map(|item| observe(item.before[0].identity.pid()))
        .collect();
    let at = now()?;
    let latest = archive.last_stamp();
    if at == 0 || latest > at {
        return None;
    }
    // A stored marker is never clamped at read time: a clock behind it (or behind the
    // evidence it follows) cannot be reported truthfully.
    let marker = match archive.final_scan {
        Some(mark) => {
            if mark.at > at || mark.sequence > at || mark.sequence <= latest || mark.at < latest {
                return None;
            }
            Some(json!({"at":mark.at,"sequence":mark.sequence}))
        }
        None => None,
    };
    let mut rows = item_rows(&archive, refreshed, at)?;
    let mut truncated = archive.truncated;
    loop {
        let mut reasons = BTreeSet::from([CoverageReason::SamplingInterval]);
        let flags = [
            (truncated, CoverageReason::CollectionTruncated),
            (archive.incomplete, CoverageReason::CollectionIncomplete),
            (rows.refresh_incomplete, CoverageReason::RefreshIncomplete),
            (
                marker.is_some() || terminal,
                CoverageReason::RootExitedUnattributable,
            ),
            (
                marker.is_none() && terminal,
                CoverageReason::FinalScanNotRecorded,
            ),
        ];
        reasons.extend(
            flags
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, reason)| *reason),
        );
        let present = rows.items.iter().any(|row| row["state"] == "alive");
        let (root, generation) = (Some(&archive.root), Some(archive.generation.as_str()));
        let mut value = report(root, generation, at, &reasons);
        value["inventory"] = json!(if rows.items.is_empty() && !truncated {
            "unknown"
        } else {
            "partial"
        });
        value["state"] = json!(if present { "present" } else { "unknown" });
        value["truncated"] = json!(truncated);
        value["nodes"] = json!(rows.nodes);
        value["items"] = json!(rows.items);
        value["final_scan"] = marker.clone().unwrap_or(Value::Null);
        if serde_json::to_vec(&value).ok()?.len() <= REPORT_LIMIT {
            return Some(value);
        }
        let removed = rows.items.pop()?;
        rows.nodes
            .truncate(usize::try_from(removed["chain"][0].as_u64()?).ok()?);
        truncated = true;
    }
}

struct Rows {
    items: Vec<Value>,
    nodes: Vec<Value>,
    refresh_incomplete: bool,
}

/// The refreshed items, live ones first, each with its own chain of the shared node list.
fn item_rows(archive: &Archive, refreshed: Vec<Option<SurvivorSample>>, at: u64) -> Option<Rows> {
    let mut out = Rows {
        items: Vec::new(),
        nodes: Vec::new(),
        refresh_incomplete: false,
    };
    let mut candidates: Vec<_> = archive.items.iter().zip(refreshed).collect();
    candidates.sort_by_key(|(item, sample)| {
        let leaf = &item.before[0].identity;
        !sample.as_ref().is_some_and(|s| {
            &s.identity == leaf
                && !s.zombie
                && s.at <= at
                && item.after.iter().all(|after| after.at <= s.at)
        })
    });
    for (item, observed) in candidates {
        let start = out.nodes.len();
        let leaf = &item.before[0].identity;
        let newest = item.after.iter().map(|s| s.at).max()?;
        out.nodes.extend(item.before.iter().zip(&item.after).map(|(before, after)| {
            json!({"before":sample(before,before.at),"after":sample(after,after.at)})
        }));
        let observed = observed.filter(|s| {
            s.at >= newest
                && s.at <= at
                && (1..=i32::MAX as u32).contains(&s.ppid)
                && s.identity.pid() == leaf.pid()
        });
        out.refresh_incomplete |= observed.is_none();
        let state = match &observed {
            Some(s) if &s.identity == leaf && s.zombie => "dead",
            Some(s) if &s.identity == leaf => "alive",
            _ => "unknown",
        };
        out.items.push(json!({"name":item.name,"basis":AttributionBasis::SampledAncestry.code(),
            "identity":identity(leaf),"generation":archive.generation,
            "chain":(start..out.nodes.len()).collect::<Vec<_>>(),"state":state,
            "refresh":{"at":observed.as_ref().map_or(at,|s|s.at),"sequence":at,"freshness":"current",
                       "result":if observed.is_some() {"observed"} else {"inaccessible"},
                       "observation":observed.as_ref().map(|s|sample(s,at))}}));
    }
    Some(out)
}
