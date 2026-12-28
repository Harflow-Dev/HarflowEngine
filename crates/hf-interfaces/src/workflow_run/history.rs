use hf_application::workflow::ports::DefinitionCodec;
use std::cmp::Ordering;

use super::{OutputRefusal, compact::compact, output::*};
use crate::workflow::json_render::ascii_dumps_len;

/// Page supplied read documents with their existing derived values.
pub fn history_page(
    codec: &dyn DefinitionCodec,
    runs: &[JsonObject],
    offset: i64,
    limit: i64,
) -> Result<JsonObject, OutputRefusal> {
    if offset < 0 || !(1..=100).contains(&limit) {
        return Err(OutputRefusal(
            "offset must be nonnegative; limit must be 1–100".to_string(),
        ));
    }
    let active = |o: &JsonObject| !terminal(o) || has(o, "settling");
    let mut ordered: Vec<_> = runs.iter().collect();
    ordered.sort_by(|a, b| {
        active(b)
            .cmp(&active(a))
            .then_with(|| stamp_cmp(&val(b, "created_at"), &val(a, "created_at")))
    });
    let offset = offset as usize;
    let mut rows = Vec::new();
    let mut size = 2;
    for run in ordered.into_iter().skip(offset).take(limit as usize) {
        let row = history_row(codec, run);
        let additional = ascii_dumps_len(&row) + if rows.is_empty() { 0 } else { 2 };
        if !rows.is_empty() && size + additional > 256 * 1024 {
            break;
        }
        size += additional;
        rows.push(row);
    }
    let next = offset + rows.len();
    Ok(object([
        ("runs", Json::Array(rows)),
        (
            "next_offset",
            if next < runs.len() {
                count(next)
            } else {
                Json::Null
            },
        ),
    ]))
}

fn stamp_cmp(a: &Json, b: &Json) -> Ordering {
    match (a, b) {
        (Json::Int(a), Json::Int(b)) => a.cmp(b),
        (Json::Float(a), Json::Float(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
        (Json::Int(a), Json::Float(b)) => int_float_cmp(a, *b),
        (Json::Float(a), Json::Int(b)) => int_float_cmp(b, *a).reverse(),
        _ => Ordering::Equal,
    }
}

fn int_float_cmp(a: &hf_domain::workflow::json::JsonInt, b: f64) -> Ordering {
    let integral = format!("{:.0}", b.trunc().abs());
    let Some(integer) = hf_domain::workflow::json::JsonInt::parse(b <= -1.0, &integral) else {
        return Ordering::Equal;
    };
    a.cmp(&integer)
        .then_with(|| 0.0_f64.partial_cmp(&b.fract()).unwrap_or(Ordering::Equal))
}

fn history_row(codec: &dyn DefinitionCodec, run: &JsonObject) -> Json {
    let mut row = compact(codec, run);
    row.insert("repo_path", clipped(run, "repo_path", 1000));
    row.insert("prompt", clipped(run, "prompt", 2000));
    row.insert(
        "prompt_truncated",
        Json::Bool(text(run, "prompt").chars().count() > 2000),
    );
    row.insert("decisions", decisions(run, 2000));
    row.insert("backends", backends(run));
    let mut labels = JsonObject::new();
    for node in nodes(map(run, "definition"), "nodes").take(100) {
        let id: String = text(node, "id").chars().take(100).collect();
        labels.insert(
            &id,
            clipped(node, if has(node, "title") { "title" } else { "id" }, 200),
        );
    }
    row.insert("node_labels", Json::Object(labels));
    let activations = arr(run, "activations");
    row.insert(
        "activations",
        Json::Array(
            activations[activations.len().saturating_sub(40)..]
                .iter()
                .filter_map(Json::as_object)
                .map(activation)
                .collect(),
        ),
    );
    row.insert(
        "activations_truncated",
        Json::Bool(
            activations.len() > 40 || nodes(run, "activations").any(|a| arr(a, "tasks").len() > 10),
        ),
    );
    let mut row = Json::Object(row);
    if ascii_dumps_len(&row) > 48 * 1024
        && let Some(o) = row.as_object_mut()
    {
        o.remove("node_labels");
        o.insert("activations", Json::Array(Vec::new()));
        o.insert("activations_truncated", Json::Bool(true));
    }
    row
}

fn activation(a: &JsonObject) -> Json {
    let mut row = JsonObject::new();
    for key in ["id", "node_id", "role", "status", "created_at"] {
        if let Some(v) = a.get(key) {
            row.insert(key, v.as_str().map_or_else(|| v.clone(), |s| cut(s, 100)));
        }
    }
    let tasks = arr(a, "tasks");
    row.insert(
        "tasks",
        Json::Array(
            tasks[tasks.len().saturating_sub(10)..]
                .iter()
                .filter_map(Json::as_object)
                .map(|t| obj(["task_id", "status"].map(|k| (k, clipped(t, k, 100)))))
                .collect(),
        ),
    );
    Json::Object(row)
}
