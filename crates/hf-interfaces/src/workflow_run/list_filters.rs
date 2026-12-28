//! Validation and normalization of run-list filters.

use std::collections::BTreeSet;

use hf_application::workflow_run::{
    filters::{RunFilters, RunScope},
    meta::fold_title,
};
use hf_domain::{
    ctl::iso_parse::aware_micros, workflow::json::Json, workflow_run::status::RunStatus,
};

use super::OutputRefusal;
use crate::workflow::repr::repr_of;

const FILTERS: &str = "workflow_id, repo, status, since, before, title_contains, scope";
const STATUSES: &str = "pending, starting, building, running, pausing, paused, needs_input, needs_attention, cancelling, completed, failed, cancelled";

pub fn parse_filters(filters: &Json) -> Result<RunFilters, OutputRefusal> {
    let source = filters.as_object().ok_or_else(|| {
        OutputRefusal(format!(
            "run listing filters must be an object; accepted filters: {FILTERS}"
        ))
    })?;
    let unknown = source.keys().filter(|name| {
        !matches!(
            *name,
            "workflow_id" | "repo" | "status" | "since" | "before" | "title_contains" | "scope"
        )
    });
    if let Some(names) = unknown_names(unknown) {
        return Err(OutputRefusal(format!(
            "unknown run listing filters: {names}; accepted filters: {FILTERS}"
        )));
    }
    let mut result = RunFilters::default();
    for (key, value) in source.iter().filter(|(_, value)| !value.is_null()) {
        match key {
            "workflow_id" => result.workflow_id = Some(nonblank(key, value, 200)?.to_string()),
            "repo" => result.repo = Some(nonblank(key, value, 4096)?.to_string()),
            "status" => result.status = Some(statuses(value)?),
            "since" => result.since = Some(timestamp(key, value)?),
            "before" => result.before = Some(timestamp(key, value)?),
            "title_contains" => {
                result.title_contains = Some(fold_title(nonblank(key, value, 200)?))
            }
            "scope" => result.scope = scope(value)?,
            _ => {}
        }
    }
    Ok(result)
}

fn unknown_names<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut seen = BTreeSet::new();
    let list = names
        .filter(|name| seen.insert(*name))
        .map(|name| repr_of(&Json::text(name)))
        .collect::<Vec<_>>();
    (!list.is_empty()).then(|| list.join(", "))
}

fn nonblank<'a>(key: &str, value: &'a Json, limit: usize) -> Result<&'a str, OutputRefusal> {
    value
        .as_str()
        .filter(|s| {
            s.len() <= limit
                && s.chars()
                    .any(|c| !c.is_whitespace() && !matches!(c, '\u{1c}'..='\u{1f}'))
        })
        .ok_or_else(|| {
            OutputRefusal(format!(
                "{key} must be a nonblank string of at most {limit} UTF-8 bytes"
            ))
        })
}

fn statuses(value: &Json) -> Result<Vec<String>, OutputRefusal> {
    let malformed = || {
        OutputRefusal(format!(
            "status must be a nonempty list of run statuses: {STATUSES}"
        ))
    };
    let names = match value {
        Json::Str(name) => vec![name.as_str()],
        Json::Array(values) if !values.is_empty() => values
            .iter()
            .map(|value| value.as_str().ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        _ => return Err(malformed()),
    };
    if let Some(names) = unknown_names(
        names
            .iter()
            .copied()
            .filter(|name| RunStatus::parse(name).is_none()),
    ) {
        return Err(OutputRefusal(format!(
            "unknown run statuses: {names}; accepted: {STATUSES}"
        )));
    }
    let mut names: Vec<_> = names.into_iter().map(str::to_string).collect();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

fn scope(value: &Json) -> Result<Option<RunScope>, OutputRefusal> {
    match value.as_str() {
        Some("all") => Ok(None),
        Some("root") => Ok(Some(RunScope::Root)),
        Some("nested") => Ok(Some(RunScope::Nested)),
        _ => Err(OutputRefusal(
            "scope must be one of: all, root, nested".to_string(),
        )),
    }
}

fn timestamp(key: &str, value: &Json) -> Result<f64, OutputRefusal> {
    let text = value
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 200)
        .ok_or_else(|| {
            OutputRefusal(format!(
                "{key} must be an ISO8601 timestamp with timezone of at most 200 UTF-8 bytes"
            ))
        })?;
    aware_micros(&text.replace('Z', "+00:00"))
        .and_then(|micros| {
            // Parse the exact decimal to avoid rounding the integer before scaling it.
            let sign = if micros < 0 { "-" } else { "" };
            let magnitude = micros.unsigned_abs();
            format!(
                "{sign}{}.{:06}",
                magnitude / 1_000_000,
                magnitude % 1_000_000
            )
            .parse()
            .ok()
        })
        .ok_or_else(|| OutputRefusal(format!("{key} must be an ISO8601 timestamp with timezone")))
}
