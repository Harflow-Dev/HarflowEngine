//! Counts and related headers of a page.
use super::{
    ReadError, TaskSnapshotPort, TaskView,
    gate::{Observer, timely},
    page::{Counts, ItemSize},
};
use hf_domain::{
    ctl::{caller::IdentityVerdict, task_rows::TaskRecord, text::py_repr},
    task_read::TaskId,
};
use std::time::Instant;

/// Over this many unobserved rows root-wide, no count is claimed.
const UNOBSERVED_CAP: u64 = 4096;
const BATCH_ROWS: usize = 100;
/// A page holds at most 256 KiB: half for its rows, the rest for the related headers
/// (`catalog.py` `PAGE_BYTES` and `ROW_BYTES`).
pub const PAGE_BYTES: usize = 256 * 1024;
pub const ROW_BYTES: usize = 128 * 1024;
pub const PAGE_RESERVED_BYTES: usize = 512;
const RELATED_MAX: usize = 32;
const VISITS_MAX: usize = 132;

/// `active` counts live-projected active rows under the session filter alone. An active row
/// is unobserved with a live/uncertain child or verified live owner; if any such row
/// under the filter is uncertain the count is unknown. `attention` is always zero: an
/// active row projects to `running`.
pub(crate) fn counts(
    snapshot: &dyn TaskSnapshotPort,
    observer: &mut Observer<'_>,
    session: Option<&str>,
    deadline: Instant,
) -> Result<Counts, ReadError> {
    if snapshot.unobserved_count()? > UNOBSERVED_CAP {
        return Ok(Counts::unknown());
    }
    let (mut root, mut scoped, mut uncertain) = (0u64, 0u64, false);
    let mut after = None;
    loop {
        timely(deadline)?;
        let rows = snapshot.unobserved_rows(after.clone(), BATCH_ROWS)?;
        let Some(last) = rows.last() else { break };
        after = Some((last.stamp, last.id.as_str().to_string()));
        for row in rows {
            let verdict = observer.verdict(row.process.as_ref());
            let owner = if verdict == IdentityVerdict::Dead {
                observer.verdict(row.owner.as_ref())
            } else {
                IdentityVerdict::Undecidable
            };
            let projection = hf_domain::ctl::task_projection::project(
                &row.status,
                row.exit_code,
                verdict,
                owner,
            );
            if !projection.active {
                continue;
            }
            root += 1;
            if session.is_none_or(|wanted| Some(wanted) == row.session.as_deref()) {
                scoped += 1;
                uncertain |= projection.identity_state == "uncertain";
            }
        }
    }
    Ok(Counts {
        complete: !uncertain,
        active: (!uncertain).then_some(scoped),
        active_root: Some(root),
        attention_root: Some(0),
    })
}

/// The tasks the items continue from, nearest first: 32 headers at most, 132 visits.
pub(crate) fn related(
    snapshot: &dyn TaskSnapshotPort,
    observer: &mut Observer<'_>,
    items: &[TaskView],
    size: ItemSize<'_>,
) -> Result<Vec<TaskView>, ReadError> {
    let mut bytes = 0usize;
    let mut visited: Vec<TaskId> = items
        .iter()
        .map(|item| item.record.facts.id.clone())
        .collect();
    // Linked ids stay as stored text: like the reference, a link is validated only when the
    // traversal reaches it, and an invalid stored chain root then fails the whole page.
    let mut queue: Vec<String> = Vec::new();
    for item in items {
        push_links(&mut queue, &item.record, &visited);
    }
    let mut found = Vec::new();
    while !queue.is_empty() && found.len() < RELATED_MAX && visited.len() < VISITS_MAX {
        let raw = queue.remove(0);
        let id = TaskId::new(raw.clone()).map_err(|_| {
            ReadError::InvalidParams(format!("not a valid task id: {}", py_repr(&raw)))
        })?;
        if visited.contains(&id) {
            continue;
        }
        visited.push(id.clone());
        let Some(record) = snapshot.record(&id)? else {
            continue;
        };
        let mut links = Vec::new();
        push_links(&mut links, &record, &visited);
        queue.splice(0..0, links);
        let view = observer.view(record);
        bytes += size(&view);
        // The related headers have the rest of the page, never more than the rows had.
        if bytes > PAGE_BYTES - ROW_BYTES {
            break;
        }
        found.push(view);
    }
    Ok(found)
}

fn push_links(queue: &mut Vec<String>, record: &TaskRecord, visited: &[TaskId]) {
    let facts = &record.facts;
    let links = [
        facts.continuation_of.as_ref().map(TaskId::as_str),
        facts.chain_root.raw(),
    ];
    // An empty stored link is skipped as the reference skips every falsy value.
    for link in links.into_iter().flatten().filter(|link| !link.is_empty()) {
        if !visited.iter().any(|seen| seen.as_str() == link) {
            queue.push(link.to_owned());
        }
    }
}
