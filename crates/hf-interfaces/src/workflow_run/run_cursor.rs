//! Scope-bound keyset cursors for run listing.

use crate::ctl::history_docs::lenient_base64;
use base64::{Engine, engine::general_purpose::URL_SAFE};
use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::{
    filters::{RunFilters, RunScope},
    ports::RunKey,
};
use hf_domain::workflow::json::{Json, JsonObject};

use super::OutputRefusal;
use crate::workflow::{
    json_render::{Style, render, render_object},
    json_text,
};

fn scope_value(
    codec: &dyn DefinitionCodec,
    scope: &str,
    active_only: bool,
    filters: &RunFilters,
) -> Json {
    let mut parts = vec![Json::text(scope), Json::Bool(active_only), Json::Null];
    if !filters.is_empty() {
        let mut map = JsonObject::new();
        for (name, value) in [
            (
                "workflow_id",
                filters.workflow_id.as_deref().map(Json::text),
            ),
            ("repo", filters.repo.as_deref().map(Json::text)),
            ("status", filters.status.as_deref().map(Json::texts)),
            ("since", filters.since.map(Json::Float)),
            ("before", filters.before.map(Json::Float)),
            (
                "title_contains",
                filters.title_contains.as_deref().map(Json::text),
            ),
            (
                "scope",
                filters.scope.map(|scope| {
                    Json::text(match scope {
                        RunScope::Root => "root",
                        RunScope::Nested => "nested",
                    })
                }),
            ),
        ] {
            if let Some(value) = value {
                map.insert(name, value);
            }
        }
        parts.push(Json::Str(
            codec.sha256_hex(render_object(&map, Style::Canonical).as_bytes()),
        ));
    }
    Json::Array(parts)
}

pub fn encode(
    codec: &dyn DefinitionCodec,
    scope: &str,
    active_only: bool,
    filters: &RunFilters,
    key: &RunKey,
) -> String {
    let scope = render(
        &scope_value(codec, scope, active_only, filters),
        Style::Canonical,
    );
    let id = render(&Json::text(&key.run_id), Style::Canonical);
    let stamp = render(&Json::Float(key.created_at), Style::Canonical);
    URL_SAFE.encode(format!(
        r#"{{"version":1,"scope":{scope},"id":{id},"stamp":{stamp}}}"#
    ))
}

pub fn decode(
    codec: &dyn DefinitionCodec,
    text: &str,
    scope: &str,
    active_only: bool,
    filters: &RunFilters,
) -> Result<RunKey, OutputRefusal> {
    parse_cursor(text, &scope_value(codec, scope, active_only, filters))
        .ok_or_else(|| OutputRefusal("Invalid listing cursor".to_string()))
}

fn parse_cursor(text: &str, scope: &Json) -> Option<RunKey> {
    if text.len() > 2048 || !text.is_ascii() {
        return None;
    }
    let bytes = lenient_base64(text)?;
    let value = json_text::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
    let map = value.as_object()?;
    // Python compares True == 1, here and in the scope flags below.
    if !matches!(map.get("version")?, Json::Bool(true)) && number(map.get("version")?) != Some(1.0)
    {
        return None;
    }
    let actual_scope = map.get("scope")?.as_array()?;
    let expected_scope = scope.as_array()?;
    if actual_scope.len() != expected_scope.len()
        || !actual_scope.iter().zip(expected_scope).all(|(actual, expected)| {
            actual == expected || matches!(expected, Json::Bool(flag) if number(actual) == Some(f64::from(u8::from(*flag))))
        })
    {
        return None;
    }
    let created_at = number(map.get("stamp")?).filter(|value| value.is_finite())?;
    let run_id = map.get("id")?.as_str()?;
    (run_id.chars().count() <= 100).then(|| RunKey {
        created_at,
        run_id: run_id.to_string(),
    })
}

fn number(value: &Json) -> Option<f64> {
    match value {
        Json::Float(value) => Some(*value),
        Json::Int(value) => value.to_float(),
        _ => None,
    }
}
