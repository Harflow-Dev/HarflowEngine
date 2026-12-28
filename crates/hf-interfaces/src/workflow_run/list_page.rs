//! Assemble and project ordered run-list documents.

use std::collections::BTreeSet;

use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::{
    page::{Lookup, PAGE_LIMIT, PageRequest, RunPage, list_page, named_headers, related_headers},
    ports::RunHeaderRows,
};
use hf_domain::workflow::name::is_identifier;

use super::{
    OutputRefusal,
    fields::{Vocabulary, project_run, validate_fields},
    list_filters::parse_filters,
    output::{Json, JsonObject, obj, object, text, truth},
    run_cursor,
};
use crate::workflow::json_render::{Style, render_object};

const JOINS: [&str; 2] = [
    "parent_workflow_run_id",
    "orchestrator_session_owner_run_id",
];
const RELATED_BYTES: usize = 64 * 1024;
const PAGE_BYTES: usize = 256 * 1024;

pub enum PageSelection<'a> {
    Page {
        limit: i64,
        cursor: Option<&'a str>,
        active_only: bool,
        filters: &'a Json,
    },
    Named(&'a [String]),
    Related(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ListFailure<F> {
    Refused(OutputRefusal),
    Rows(F),
}

pub fn list_run_page<R: RunHeaderRows>(
    codec: &dyn DefinitionCodec,
    rows: &R,
    scope: &str,
    selection: PageSelection<'_>,
    fields: Option<&Json>,
) -> Result<JsonObject, ListFailure<R::Failure>> {
    let filters = match &selection {
        PageSelection::Page { filters, .. } if truth(filters) => {
            parse_filters(filters).map_err(ListFailure::Refused)?
        }
        _ => Default::default(),
    };
    let selected = fields
        .filter(|value| !value.is_null())
        .map(|fields| validate_fields(fields, Vocabulary::RunHeader))
        .transpose()
        .map_err(ListFailure::Refused)?;

    let (mut page, related) = match selection {
        PageSelection::Page {
            limit,
            cursor,
            active_only,
            ..
        } => {
            let limit = usize::try_from(limit)
                .ok()
                .filter(|limit| (1..=PAGE_LIMIT).contains(limit))
                .ok_or_else(|| {
                    ListFailure::Refused(OutputRefusal("limit must be 1–100".to_string()))
                })?;
            let before = cursor
                .map(|cursor| run_cursor::decode(codec, cursor, scope, active_only, &filters))
                .transpose()
                .map_err(ListFailure::Refused)?;
            let request = PageRequest {
                limit,
                before,
                active_only,
                filters: &filters,
            };
            let mut result = list_page(rows, &request).map_err(ListFailure::Rows)?;
            let cursor = result
                .next
                .as_ref()
                .map(|key| Json::Str(run_cursor::encode(codec, scope, active_only, &filters, key)));
            let items = std::mem::take(&mut result.items);
            let mut page = base_page(cursor, result.has_more);
            append_metadata(&mut page, &result);
            let related = page_links(rows, &mut page, items)?;
            (page, related)
        }
        PageSelection::Named(ids) => {
            validate_named(ids).map_err(ListFailure::Refused)?;
            let items = named_headers(rows, ids).map_err(ListFailure::Rows)?;
            let mut page = base_page(None, false);
            if items.placeholders {
                mark_incomplete(&mut page);
            }
            let related = page_links(rows, &mut page, items.headers)?;
            (page, related)
        }
        PageSelection::Related(id) => {
            let related = related_headers(rows, &[id.to_string()], RELATED_BYTES, &size)
                .map_err(ListFailure::Rows)?;
            (base_page(None, false), related)
        }
    };
    let placeholders = related.placeholders;
    let (related, item_fields) = project_related(related.headers, selected);
    if let Some(selected) = item_fields
        && let Some(items) = page.get_mut("items").and_then(Json::as_array_mut)
    {
        for item in items {
            if let Json::Object(header) = item {
                *header = project_run(header, &selected);
            }
        }
    }
    page.insert("related_headers", array(related));
    if placeholders {
        mark_incomplete(&mut page);
    }
    Ok(page)
}

/// Flags already on the page keep their place, as in the reference.
fn mark_incomplete(page: &mut JsonObject) {
    page.insert("counts_complete", Json::Bool(false));
    page.insert("history_incomplete", Json::Bool(true));
}

fn validate_named(ids: &[String]) -> Result<(), OutputRefusal> {
    if ids.iter().any(|id| !is_identifier(id)) {
        return Err(OutputRefusal(
            "Identifiers must contain 1–100 letters, digits, dots, dashes or underscores"
                .to_string(),
        ));
    }
    if ids.len() > PAGE_LIMIT {
        return Err(OutputRefusal(
            "At most 100 identifiers may be requested".to_string(),
        ));
    }
    Ok(())
}

fn base_page(cursor: Option<Json>, has_more: bool) -> JsonObject {
    object([
        ("items", Json::Array(Vec::new())),
        ("next_cursor", cursor.unwrap_or(Json::Null)),
        ("has_more", Json::Bool(has_more)),
        ("bootstrap_pending", Json::Bool(false)),
    ])
}

fn append_metadata(page: &mut JsonObject, result: &RunPage) {
    page.insert("history_incomplete", Json::Bool(result.history_incomplete));
    page.insert(
        "catalog_state",
        obj([
            ("status", Json::text("ready")),
            ("source", Json::text("workflow_catalog")),
            ("pending_records", Json::int(0)),
            ("blocked_records", Json::int(0)),
        ]),
    );
    if let Some(incomplete) = result.scan_incomplete {
        page.insert("scan_incomplete", Json::Bool(incomplete));
    }
    for (key, count) in [
        ("total_active_count", result.counts.total_active_count),
        (
            "total_active_root_count",
            result.counts.total_active_root_count,
        ),
        (
            "total_attention_root_count",
            result.counts.total_attention_root_count,
        ),
    ] {
        page.insert(key, count.map_or(Json::Null, count_json));
    }
    page.insert("counts_complete", Json::Bool(result.counts.counts_complete));
}

fn count_json(count: u64) -> Json {
    hf_domain::workflow::json::JsonInt::parse(false, &count.to_string())
        .map_or(Json::Null, Json::Int)
}

fn size(object: &JsonObject) -> usize {
    render_object(object, Style::Line).len()
}

fn array(items: Vec<JsonObject>) -> Json {
    Json::Array(items.into_iter().map(Json::Object).collect())
}

fn page_links<R: RunHeaderRows>(
    rows: &R,
    page: &mut JsonObject,
    items: Vec<JsonObject>,
) -> Result<Lookup, ListFailure<R::Failure>> {
    let ids: Vec<_> = items
        .iter()
        .flat_map(|item| {
            JOINS
                .into_iter()
                .map(|key| text(item, key))
                .filter(|id| !id.is_empty())
        })
        .map(str::to_string)
        .collect();
    page.insert("items", array(items));
    let budget = RELATED_BYTES.min(PAGE_BYTES.saturating_sub(size(page) + 2048));
    related_headers(rows, &ids, budget, &size).map_err(ListFailure::Rows)
}

fn project_related(
    related: Vec<JsonObject>,
    selected: Option<BTreeSet<String>>,
) -> (Vec<JsonObject>, Option<BTreeSet<String>>) {
    let Some(mut selected) = selected else {
        return (related, None);
    };
    let related: Vec<_> = related
        .iter()
        .map(|header| project_run(header, &selected))
        .collect();
    if !related.is_empty() {
        selected.extend(JOINS.map(str::to_string));
    }
    (related, Some(selected))
}
