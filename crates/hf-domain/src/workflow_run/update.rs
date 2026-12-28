//! Bookkeeping for a candidate after the caller's mutation.
//!
//! Interaction epoch and steering owner/revisions wait for P22, messages for
//! P18d, and notification points, evictions and errors for P18c.

use super::derive::{qualified_finished_at, semantic_identity_equal};
use super::equality::equal;
use super::status::{RunStatus, has_completion_metadata, leaves_suspension};
use crate::workflow::{
    json::{Json, JsonObject},
    tree::text,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRefusal {
    SequenceOutOfRange,
}

const SUSPENSION_FIELDS: [&str; 7] = [
    "attention_reason",
    "attention_source",
    "input_question",
    "input_question_items",
    "input_decision_id",
    "input_source",
    "optional_review_skip_available",
];

fn next_sequence(run: &JsonObject) -> Result<i64, UpdateRefusal> {
    let previous = match run.get("sequence") {
        None => Some(0),
        Some(value) => value.as_int().and_then(|number| number.to_i64()),
    };
    previous
        .and_then(|n| n.checked_add(1))
        .filter(|n| *n > 0)
        .ok_or(UpdateRefusal::SequenceOutOfRange)
}

fn newly_accepted(before: &JsonObject, candidate: &JsonObject) -> bool {
    let previous = before.get("accepted_inputs").and_then(Json::as_object);
    candidate
        .get("accepted_inputs")
        .and_then(Json::as_object)
        .is_some_and(|accepted| {
            accepted
                .keys()
                .any(|key| previous.is_none_or(|items| !items.contains_key(key)))
        })
}

fn root_markers(before: &JsonObject, run: &mut JsonObject, event: &str, sequence: i64) {
    if run
        .get("parent_link")
        .and_then(Json::as_object)
        .is_some_and(|parent| !parent.is_empty())
    {
        return;
    }
    match text(run, "status") {
        "failed" if text(before, "status") != "failed" => {
            run.insert("failed_since_sequence", Json::int(sequence));
            run.remove("failed_since_source");
        }
        "failed" if !run.contains_key("failed_since_sequence") => {
            let since = before
                .get("attention_checkpoint")
                .filter(|v| v.as_int().is_some())
                .cloned()
                .unwrap_or_else(|| Json::int(sequence - 1));
            run.insert("failed_since_sequence", since);
            run.insert("failed_since_source", Json::text("legacy"));
        }
        "failed" => {}
        _ => {
            run.remove("failed_since_sequence");
            run.remove("failed_since_source");
        }
    }
    if text(run, "status") != "paused" {
        run.remove("pause_origin");
    } else if event == "control:pause" {
        run.insert("pause_origin", Json::text("caller"));
    }
}

pub fn finish_update(
    before: &JsonObject,
    mut candidate: JsonObject,
    event: &str,
    now: f64,
    resumed: bool,
) -> Result<JsonObject, UpdateRefusal> {
    let sequence = next_sequence(&candidate)?;
    let old_status = text(before, "status");
    let leaves = leaves_suspension(old_status, text(&candidate, "status"));
    if leaves {
        for key in SUSPENSION_FIELDS {
            if let (Some(old), Some(new)) = (before.get(key), candidate.get(key))
                && equal(old, new)
            {
                candidate.remove(key);
            }
        }
    }
    let status = text(&candidate, "status");
    let finished = if !has_completion_metadata(status) {
        Json::Null
    } else if has_completion_metadata(old_status) {
        qualified_finished_at(before).cloned().unwrap_or(Json::Null)
    } else {
        Json::Float(now)
    };
    if RunStatus::parse(status).is_some_and(RunStatus::is_suspended) {
        if !candidate.contains_key("attention_checkpoint")
            || !semantic_identity_equal(before, &candidate)
        {
            candidate.insert("attention_checkpoint", Json::int(sequence));
        }
    } else {
        candidate.remove("attention_checkpoint");
    }
    candidate.insert("finished_at", finished);
    candidate.insert("updated_at", Json::Float(now));
    if resumed && (leaves || newly_accepted(before, &candidate)) {
        candidate.insert("resumed_at", Json::Float(now));
    }
    candidate.insert("sequence", Json::int(sequence));
    candidate.insert("finished_at_sequence", Json::int(sequence));
    root_markers(before, &mut candidate, event, sequence);
    for key in [
        "settling",
        "can_cancel_from_monitor",
        "monitor_cancel_reason",
    ] {
        candidate.remove(key);
    }
    Ok(candidate)
}
