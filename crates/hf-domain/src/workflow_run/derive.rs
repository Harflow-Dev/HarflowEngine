//! State derived from persisted attempts and sequence witnesses.

use super::equality::{equal, equal_fields};
use super::status::{UNSETTLED_ATTEMPTS, has_completion_metadata};
use crate::workflow::{
    json::{Json, JsonObject},
    tree::{nodes, text},
};

pub fn settling(run: &JsonObject) -> bool {
    nodes(run, "activations")
        .flat_map(|activation| nodes(activation, "tasks"))
        .any(|task| UNSETTLED_ATTEMPTS.contains(&text(task, "status")))
}

pub fn qualified_finished_at(run: &JsonObject) -> Option<&Json> {
    if !has_completion_metadata(text(run, "status")) {
        return None;
    }
    let sequence = run.get("sequence")?.as_int()?;
    if sequence.is_negative() || run.get("finished_at_sequence")?.as_int()? != sequence {
        return None;
    }
    match run.get("finished_at")? {
        stamp @ Json::Int(_) => Some(stamp),
        stamp @ Json::Float(number) if number.is_finite() => Some(stamp),
        _ => None,
    }
}

pub(super) fn semantic_identity_equal(before: &JsonObject, after: &JsonObject) -> bool {
    if !equal_fields(
        before,
        after,
        &[
            "status",
            "attention_reason",
            "failure_reason",
            "failed_decision_id",
        ],
    ) {
        return false;
    }
    let empty = JsonObject::new();
    let before_source = source(before).unwrap_or(&empty);
    let after_source = source(after).unwrap_or(&empty);
    let empty_path = Json::Array(Vec::new());
    equal_fields(before_source, after_source, &["workflow_run_id"])
        && equal(
            path(before_source).unwrap_or(&empty_path),
            path(after_source).unwrap_or(&empty_path),
        )
        && same_rows(before, after, "pending", |a, b| {
            equal_fields(
                a,
                b,
                &["id", "decision_id", "node_id", "execution_activation_id"],
            )
        })
        && same_rows(before, after, "activations", |a, b| {
            equal_fields(a, b, &["id"])
                && same_rows(a, b, "tasks", |a, b| {
                    equal_fields(a, b, &["task_id", "attempt"])
                })
        })
}

fn source(run: &JsonObject) -> Option<&JsonObject> {
    run.get("attention_source").and_then(Json::as_object)
}

fn path(source: &JsonObject) -> Option<&Json> {
    source.get("path").filter(|path| !path.is_null())
}

fn same_rows(
    before: &JsonObject,
    after: &JsonObject,
    key: &str,
    same: impl Fn(&JsonObject, &JsonObject) -> bool,
) -> bool {
    nodes(before, key)
        .map(Some)
        .chain(std::iter::once(None))
        .zip(nodes(after, key).map(Some).chain(std::iter::once(None)))
        .all(|(left, right)| match (left, right) {
            (Some(a), Some(b)) => same(a, b),
            (None, None) => true,
            _ => false,
        })
}
