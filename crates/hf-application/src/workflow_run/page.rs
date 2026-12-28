//! Bounded run listing over the authoritative header source.

use std::collections::{BTreeSet, VecDeque};

use hf_domain::workflow::{
    json::{Json, JsonObject},
    name::is_identifier,
    tree::text,
};

use super::{
    filters::{self, RunFilters},
    ports::{RunCounts, RunHeaderRows, RunKey},
};

pub const PAGE_LIMIT: usize = 100;
const SCAN_ROWS: usize = 2000;
const ROW_BYTES: usize = 128 * 1024;

pub struct PageRequest<'a> {
    pub limit: usize,
    pub before: Option<RunKey>,
    pub active_only: bool,
    pub filters: &'a RunFilters,
}

pub struct PageCounts {
    pub total_active_count: Option<u64>,
    pub total_active_root_count: Option<u64>,
    pub total_attention_root_count: Option<u64>,
    pub counts_complete: bool,
}

impl PageCounts {
    fn new(counts: &RunCounts, filtered: bool) -> Self {
        let complete = !counts.placeholders;
        Self {
            total_active_count: (complete && !filtered).then_some(counts.active),
            total_active_root_count: complete.then_some(counts.active_roots),
            total_attention_root_count: complete.then_some(counts.attention_roots),
            counts_complete: complete,
        }
    }
}

pub struct RunPage {
    pub items: Vec<JsonObject>,
    pub next: Option<RunKey>,
    pub has_more: bool,
    pub scan_incomplete: Option<bool>,
    pub counts: PageCounts,
    pub history_incomplete: bool,
}

pub fn list_page<R: RunHeaderRows>(
    rows: &R,
    request: &PageRequest<'_>,
) -> Result<RunPage, R::Failure> {
    let limit = request.limit.clamp(1, PAGE_LIMIT);
    let filtered = !request.filters.is_empty();
    let metadata_filter = request.filters.workflow_id.is_some()
        || request.filters.repo.is_some()
        || request.filters.title_contains.is_some()
        || request.filters.scope.is_some();
    let window = if filtered { SCAN_ROWS } else { limit };
    let batch = rows.walk(request.active_only, request.before.as_ref(), window + 1)?;
    let rows_beyond = batch.len() > window;
    let mut items = Vec::new();
    let mut used = 512;
    let mut last_returned = None;
    let mut last_examined = None;
    let mut omitted_match = false;
    for row in batch.into_iter().take(window) {
        if (metadata_filter && is_placeholder(&row.header))
            || !filters::matches(
                request.filters,
                &row.meta,
                text(&row.header, "status"),
                row.key.created_at,
            )
        {
            last_examined = Some(row.key);
            continue;
        }
        if items.len() == limit || row.stored_bytes > ROW_BYTES - used {
            omitted_match = true;
            break;
        }
        used += row.stored_bytes;
        last_examined = Some(row.key.clone());
        last_returned = Some(row.key);
        items.push(row.header);
    }
    let next = if omitted_match || (!filtered && rows_beyond) {
        last_returned
    } else if rows_beyond {
        last_examined
    } else {
        None
    };
    let scan_incomplete = filtered.then_some(!omitted_match && rows_beyond && items.len() < limit);
    let counts = rows.counts()?;
    Ok(RunPage {
        items,
        has_more: omitted_match || rows_beyond,
        next,
        scan_incomplete,
        counts: PageCounts::new(&counts, filtered),
        history_incomplete: counts.placeholders,
    })
}

fn is_placeholder(header: &JsonObject) -> bool {
    matches!(header.get("needs_direct_lookup"), Some(Json::Bool(true)))
}

fn lookup<R: RunHeaderRows>(rows: &R, id: &str) -> Result<Option<JsonObject>, R::Failure> {
    Ok(rows
        .header(id)?
        .map(|row| row.header)
        .filter(|header| !is_placeholder(header)))
}

pub fn named_headers<R: RunHeaderRows>(
    rows: &R,
    run_ids: &[String],
) -> Result<Vec<JsonObject>, R::Failure> {
    let mut seen = BTreeSet::new();
    let mut headers = Vec::new();
    for id in run_ids.iter().take(PAGE_LIMIT) {
        if seen.insert(id)
            && let Some(header) = lookup(rows, id)?
        {
            headers.push(header);
        }
    }
    Ok(headers)
}

pub fn related_headers<R: RunHeaderRows>(
    rows: &R,
    run_ids: &[String],
    byte_budget: usize,
    size: &dyn Fn(&JsonObject) -> usize,
) -> Result<Vec<JsonObject>, R::Failure> {
    let mut queue: VecDeque<_> = run_ids.iter().cloned().collect();
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    let mut remaining = byte_budget;
    while seen.len() < 32
        && let Some(id) = queue.pop_front()
    {
        if !seen.insert(id.clone()) || !is_identifier(&id) {
            continue;
        }
        let Some(header) = lookup(rows, &id)? else {
            continue;
        };
        let bytes = size(&header);
        if bytes > remaining {
            break;
        }
        remaining -= bytes;
        // Prepend links in catalog order, ahead of the remaining seeds.
        for key in [
            "orchestrator_session_owner_run_id",
            "root_workflow_run_id",
            "parent_workflow_run_id",
        ] {
            let link = text(&header, key);
            if !link.is_empty() && !seen.contains(link) {
                queue.push_front(link.to_string());
            }
        }
        result.push(header);
    }
    Ok(result)
}
