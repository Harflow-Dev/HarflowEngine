const COMPACT_EXTRA: &[&str] = &[
    "approval_summary",
    "attention_reason",
    "checklist_disposition",
    "checkout_wait",
    "child_invocations",
    "current_stage",
    "decision_errors",
    "details",
    "failure_reason",
    "input_delivery_receipt",
    "input_question",
    "input_question_items",
    "input_source",
    "interaction_history",
    "interaction_history_truncated",
    "interaction_state",
    "messages",
    "messages_truncated",
    "monitor_controls",
    "on_demand_calls_count",
    "on_demand_state",
    "orchestrator_mode",
    "orchestrator_session_owner_run_id",
    "parent_execution_id",
    "parent_workflow_run_id",
    "pending_attention",
    "pending_inputs",
    "pending_steering_count",
    "progress",
    "question_items",
    "reason",
    "resolved_from",
    "resource_held_waiting_for_slot",
    "resource_wait",
    "resource_waits",
    "resources",
    "response_version",
    "root_workflow_run_id",
    "steering_summary",
    "summary",
    "suspended_via_root",
    "tree_settling",
    "usage_limit_recovery",
    "wait_reason",
    "workflow_id",
    "worktree",
];
const HEADER_EXTRA: &[&str] = &[
    "backends",
    "decisions",
    "prompt",
    "prompt_truncated",
    "repo_path",
    "sessions",
];
const STATUS_EXTRA: &[&str] = &["on_demand_nodes", "technical_plan_truncated"];

use super::{OutputRefusal, compact::IDENTITY, compact_budget::ACTION, output::*};
use crate::workflow::repr::repr_of;
use hf_domain::workflow_run::known_root_fields;
use std::collections::BTreeSet;

const REQUIRED: &[&str] = &["created_at", "status", "updated_at", "workflow_run_id"];

#[derive(Clone, Copy)]
pub enum Vocabulary {
    RunHeader,
    RunStatus,
}

pub fn validate_fields(
    fields: &Json,
    vocabulary: Vocabulary,
) -> Result<BTreeSet<String>, OutputRefusal> {
    let mut names: BTreeSet<_> = IDENTITY.iter().chain(COMPACT_EXTRA).copied().collect();
    let subject = match vocabulary {
        Vocabulary::RunHeader => {
            names.extend(HEADER_EXTRA.iter().copied());
            "run header"
        }
        Vocabulary::RunStatus => {
            names.extend(known_root_fields());
            names.extend(STATUS_EXTRA.iter().copied());
            "run status"
        }
    };
    let accepted = names.iter().copied().collect::<Vec<_>>().join(", ");
    let required = REQUIRED.join(", ");
    let identity = format!("Identity and status fields are always included: {required}");
    let Some(rows) = fields.as_array() else {
        return Err(OutputRefusal(format!(
            "fields must be a list of {subject} field names, not {}; accepted: {accepted}",
            kind(fields)
        )));
    };
    if rows.is_empty() {
        return Err(OutputRefusal(format!(
            "fields must be a nonempty list of {subject} field names; accepted: {accepted}. {identity}"
        )));
    }
    let bad: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, v)| v.as_str().is_none())
        .map(|(i, v)| format!("index {i} is {}", kind(v)))
        .collect();
    if !bad.is_empty() {
        return Err(OutputRefusal(format!(
            "fields entries must be strings; {}",
            bad.join(", ")
        )));
    }
    let mut seen = BTreeSet::new();
    let unknown: Vec<_> = rows
        .iter()
        .filter(|v| {
            v.as_str()
                .is_some_and(|s| !names.contains(s) && seen.insert(s))
        })
        .map(repr_of)
        .collect();
    if !unknown.is_empty() {
        return Err(OutputRefusal(format!(
            "unknown {subject} fields: {}; accepted: {accepted}. {identity}",
            unknown.join(", ")
        )));
    }
    Ok(REQUIRED
        .iter()
        .copied()
        .chain(rows.iter().filter_map(Json::as_str))
        .map(str::to_string)
        .collect())
}

fn kind(v: &Json) -> &'static str {
    match v {
        Json::Null => "NoneType",
        Json::Bool(_) => "bool",
        Json::Int(_) => "int",
        Json::Float(_) => "float",
        Json::Str(_) => "str",
        Json::Array(_) => "list",
        Json::Object(_) => "dict",
    }
}

pub fn project_run(item: &JsonObject, selected: &BTreeSet<String>) -> JsonObject {
    select(item, |k, _| {
        selected.contains(k)
            || k.strip_suffix("_truncated")
                .is_some_and(|name| selected.contains(name))
            || [
                "needs_direct_lookup",
                "index_blocker",
                "note",
                "resolved_from",
            ]
            .contains(&k)
            || (text(item, "status") == "needs_input"
                && (ACTION.contains(&k)
                    || [
                        "input_question_truncated",
                        "input_decision_id",
                        "interaction_owner",
                        "pending_input_count",
                    ]
                    .contains(&k)))
    })
}
