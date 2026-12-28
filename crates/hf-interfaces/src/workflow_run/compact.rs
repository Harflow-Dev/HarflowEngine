use hf_application::workflow::{identity::workflow_identity, ports::DefinitionCodec};
use hf_domain::workflow_run::{derive::qualified_finished_at, status::SETTLED_EXECUTIONS};

use super::{compact_budget, compact_rows, detail::VIEWS, output::*, resources};

pub(super) const IDENTITY: &[&str] = &[
    "workflow_run_id",
    "name",
    "revision",
    "goal_revision",
    "goal_replanning_required",
    "can_revise_goal",
    "goal_revision_reason",
    "kind",
    "status",
    "created_at",
    "updated_at",
    "finished_at",
    "resumed_at",
    "interaction_owner",
    "settling",
    "can_cancel_from_monitor",
    "monitor_cancel_reason",
    "input_decision_id",
    "optional_review_skip_available",
    "execution_contract",
    "draft_revision",
    "scheduling_policy",
    "preview_hash",
    "pending_input_count",
    "pending_attention_count",
    "attention_checkpoint_id",
];

/// Project the supplied read document, including the derived values it already carries.
pub fn compact(codec: &dyn DefinitionCodec, run: &JsonObject) -> JsonObject {
    let mut result = identity(codec, run);
    compact_rows::waiting(run, &mut result);
    let link = has(run, "parent_link");
    if link || has(run, "dependency_tree") {
        let suspended = has(run, "suspended_via_root");
        result.insert(
            "tree_settling",
            Json::Bool(has(run, "settling") || !terminal(run) || suspended),
        );
        if suspended {
            result.insert("suspended_via_root", Json::Bool(true));
        }
    }
    if let Some(d) = run.get("checklist_disposition").and_then(Json::as_object) {
        let mut row = ordered(d, &["status", "execution_id", "decision_id"], 100);
        let reason = d.get("reason").map_or_else(String::new, string);
        row.insert("reason", cut(&reason, 256));
        row.insert("reason_truncated", Json::Bool(reason.chars().count() > 256));
        result.insert("checklist_disposition", Json::Object(row));
    }
    if let Some(recovery) = run
        .get("orchestrator_usage_recovery")
        .and_then(Json::as_object)
    {
        result.insert(
            "usage_limit_recovery",
            super::recovery::usage_recovery(recovery),
        );
    }
    metadata(run, &mut result);
    let actionable = text(run, "status") == "needs_input";
    narrative(run, &mut result, actionable);
    resources::resources(run, &mut result);
    resources::executions(run, &mut result);
    compact_budget::bound(&mut result, actionable);
    result
}

fn identity(codec: &dyn DefinitionCodec, run: &JsonObject) -> JsonObject {
    let mut result = JsonObject::new();
    for key in IDENTITY {
        if let Some(v) = run.get(key).filter(|v| scalar(v)) {
            result.insert(key, v.clone());
        }
    }
    merge(&mut result, &steering(run));
    if let Some(v) = run.get("monitor_controls") {
        result.insert("monitor_controls", v.clone());
    }
    if let Some(v @ Json::Object(_)) = run.get("resolved_from") {
        result.insert("resolved_from", v.clone());
    }
    compact_rows::messages(run, &mut result);
    compact_rows::interaction(run, &mut result);
    result.insert(
        "finished_at",
        qualified_finished_at(run).cloned().unwrap_or(Json::Null),
    );
    let definition = map(run, "definition");
    if text(run, "kind") != "builder" && (has(definition, "workflow_id") || has(definition, "name"))
    {
        result.insert(
            "workflow_id",
            Json::Str(workflow_identity(codec, definition)),
        );
    }
    if let Some(v @ Json::Object(_)) = run.get("approval_summary") {
        result.insert("approval_summary", v.clone());
    }
    let link = map(run, "parent_link");
    if !link.is_empty() {
        for (target, source) in [
            ("parent_workflow_run_id", "workflow_run_id"),
            ("root_workflow_run_id", "root_workflow_run_id"),
            ("parent_execution_id", "execution_id"),
        ] {
            result.insert(target, clipped(link, source, 100));
        }
        result.insert(
            "orchestrator_mode",
            run.get("orchestrator_mode")
                .map_or_else(|| Json::text("child"), |v| cut(&string(v), 20)),
        );
    }
    if has(run, "orchestrator_session_owner_run_id") {
        result.insert(
            "orchestrator_session_owner_run_id",
            clipped(run, "orchestrator_session_owner_run_id", 100),
        );
    }
    result
}

fn metadata(run: &JsonObject, result: &mut JsonObject) {
    result.insert(
        "on_demand_calls_count",
        count(arr(run, "on_demand_calls").len()),
    );
    result.insert(
        "on_demand_state",
        run.get("on_demand_state").cloned().unwrap_or_else(|| {
            obj([
                ("kind", Json::text("deciding")),
                ("node_id", Json::Null),
                ("title", Json::Null),
            ])
        }),
    );
    result.insert("response_version", Json::int(1));
    result.insert(
        "details",
        obj([
            ("tool", Json::text("get_workflow_run_detail")),
            (
                "views",
                Json::Array(VIEWS.iter().map(|(view, _)| Json::text(view)).collect()),
            ),
        ]),
    );
    result.insert(
        "progress",
        obj([
            ("executions", count(arr(run, "activations").len())),
            (
                "active",
                count(
                    nodes(run, "activations")
                        .filter(|a| resources::active(a))
                        .count(),
                ),
            ),
            (
                "settled",
                count(
                    nodes(run, "activations")
                        .filter(|a| SETTLED_EXECUTIONS.contains(&text(a, "status")))
                        .count(),
                ),
            ),
        ]),
    );
}

fn narrative(run: &JsonObject, result: &mut JsonObject, actionable: bool) {
    for key in [
        "input_question",
        "reason",
        "wait_reason",
        "failure_reason",
        "attention_reason",
        "summary",
    ] {
        if let Some(value) = run.get(key) {
            let text = string(value);
            let full = actionable && key == "input_question";
            result.insert(
                key,
                if full {
                    Json::text(&text)
                } else {
                    cut(&text, 2000)
                },
            );
            result.insert(
                &format!("{key}_truncated"),
                Json::Bool(!full && text.chars().count() > 2000),
            );
            if full {
                let items = compact_rows::items(run, "input_question_items", &text);
                result.insert("input_question_items", items.clone());
                result.insert("question_items", items);
            }
        }
    }
}
