use super::output::*;
use crate::workflow::json_render::ascii_entries_len;

pub(super) const ACTION: &[&str] = &[
    "input_question",
    "question_items",
    "pending_inputs",
    "pending_attention",
    "input_question_items",
];
const LIMIT: usize = 24 * 1024 - 2048;

pub(super) fn bound(result: &mut JsonObject, actionable: bool) {
    truncate(result, 2000, |key| !actionable || !ACTION.contains(&key));
    if metadata_size(result) > LIMIT {
        reduce_messages(result);
    }
    if metadata_size(result) > LIMIT {
        reduce_resources(result);
    }
}

fn included(o: &JsonObject, key: &str) -> bool {
    !ACTION.contains(&key)
        || (key == "input_question" && o.get("input_question_truncated").is_none_or(truth))
}

fn metadata_size(result: &JsonObject) -> usize {
    ascii_entries_len(result.iter().filter(|(k, _)| included(result, k)))
}

fn truncate(o: &mut JsonObject, n: usize, include: impl Fn(&str) -> bool) {
    let edits: Vec<_> = o
        .iter()
        .filter_map(|(key, value)| {
            let s = value.as_str()?;
            (include(key) && s.chars().count() > n).then(|| (key.to_string(), cut(s, n)))
        })
        .collect();
    for (key, value) in edits {
        o.insert(&key, value);
        o.insert(&format!("{key}_truncated"), Json::Bool(true));
    }
}

fn reduce_text(o: &mut JsonObject, n: usize) {
    let excluded: Vec<_> = ACTION.iter().copied().filter(|k| !included(o, k)).collect();
    truncate(o, n, |k| !excluded.contains(&k));
}

fn reduce_messages(result: &mut JsonObject) {
    let mut truncated = false;
    if let Some(rows) = result.get_mut("messages").and_then(Json::as_array_mut) {
        for row in rows.iter_mut().filter_map(Json::as_object_mut) {
            if row.remove("text").is_some() {
                row.insert("text_truncated", Json::Bool(true));
                truncated = true;
            }
        }
    }
    if truncated {
        result.insert("messages_truncated", Json::Bool(true));
    }
    result.remove("decision_errors");
    reduce_text(result, 200);
}

fn reduce_resources(result: &mut JsonObject) {
    result.insert("current_stage", Json::Array(Vec::new()));
    result.remove("checkout_wait");
    for field in ["resources", "resource_wait", "resource_waits", "worktree"] {
        if result.remove(field).is_some() {
            result.insert(&format!("{field}_truncated"), Json::Bool(true));
        }
    }
    reduce_text(result, 64);
}
