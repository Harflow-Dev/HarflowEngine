use super::{OutputRefusal, output::*, resources};
use crate::ctl::history_docs::lenient_base64;
use crate::workflow::{
    json_render::{Style, render},
    json_text::parse,
};
use base64::{Engine, engine::general_purpose::URL_SAFE};
use hf_application::workflow::ports::DefinitionCodec;

pub(super) const VIEWS: &[(&str, &str)] = &[
    ("executions", "activations"),
    ("decisions", "decisions"),
    ("checklist", "tasks"),
    ("checklist_disposition", "checklist_disposition"),
    ("technical_plan", "technical_plan"),
    ("definition", "definition"),
    ("owner_contracts", "owner_contracts"),
    ("question", "input_question"),
    ("reason", "reason"),
    ("wait_reason", "wait_reason"),
    ("checkout_wait", "checkout_wait"),
    ("summary", "summary"),
    ("failure_reason", "failure_reason"),
    ("attention_reason", "attention_reason"),
    ("builder_draft", "builder_draft"),
    ("generated_definition", "generated_definition"),
    ("resources", "resources"),
    ("resource_wait", "resource_wait"),
    ("resource_waits", "resource_waits"),
    ("worktree", "worktree"),
    ("source_repo_path", "source_repo_path"),
    ("on_demand_nodes", "on_demand_nodes"),
    ("on_demand_calls", "on_demand_calls"),
    ("on_demand_state", "on_demand_state"),
    ("goal", "goal"),
    ("goal_history", "goal_history"),
    ("goal_assessment", "goal_assessment"),
    ("tasks", "tasks"),
    ("pending", "pending"),
    ("joins", "joins"),
    ("released_parallel_groups", "released_parallel_groups"),
    ("exhausted_retry_edges", "exhausted_retry_edges"),
    ("input_question", "input_question"),
    ("orchestrator_usage_recovery", "orchestrator_usage_recovery"),
    ("worker_usage_recovery", "worker_usage_recovery"),
    ("usage_recovery_history", "usage_recovery_history"),
    ("editing_definition", "editing_definition"),
    ("source_saved_definition", "source_saved_definition"),
    ("prompt", "prompt"),
    ("steering_summary", "steering_summary"),
    ("pending_steering_count", "pending_steering_count"),
    ("messages", "messages"),
    ("execution_index", "execution_index"),
];

/// Render an immutable chunk from the supplied read document and its derived values.
pub fn detail(
    codec: &dyn DefinitionCodec,
    run: &JsonObject,
    view: &str,
    cursor: Option<&str>,
    limit: i64,
) -> Result<JsonObject, OutputRefusal> {
    if !(1..=8000).contains(&limit) {
        return Err(OutputRefusal(
            "Detail limit must be between 1 and 8000 characters".to_string(),
        ));
    }
    let serialized = render(&view_value(codec, run, view)?, Style::Canonical);
    let digest = codec.sha256_hex(serialized.as_bytes());
    let run_id = val(run, "workflow_run_id");
    let identity = Json::Array(vec![run_id.clone(), Json::text(view), Json::text(&digest)]);
    let total = serialized.len();
    let offset = match cursor.filter(|s| !s.is_empty()) {
        None => 0,
        Some(cursor) => decode(cursor, &identity, total)
            .ok_or_else(|| OutputRefusal("Invalid or stale workflow detail cursor".to_string()))?,
    };
    let end = (offset + limit as usize).min(total);
    let next = if end < total {
        let body = obj([("identity", identity), ("offset", count(end))]);
        Json::Str(URL_SAFE.encode(render(&body, Style::Line)))
    } else {
        Json::Null
    };
    Ok(object([
        ("response_version", Json::int(1)),
        ("workflow_run_id", run_id),
        ("view", Json::text(view)),
        ("encoding", Json::text("json")),
        ("content_sha256", Json::Str(digest)),
        ("offset", count(offset)),
        ("total_characters", count(total)),
        ("chunk", Json::text(&serialized[offset..end])),
        ("next_cursor", next),
    ]))
}

fn view_value(
    codec: &dyn DefinitionCodec,
    run: &JsonObject,
    view: &str,
) -> Result<Json, OutputRefusal> {
    match view {
        "steering_summary" | "pending_steering_count" => Ok(val(&steering(run), view)),
        "resource_waits" => Ok(resources::waits(run, usize::MAX)),
        "execution_index" => Ok(Json::Array(
            arr(run, "activations")
                .iter()
                .filter_map(|a| {
                    let activation = a.as_object()?;
                    Some(obj([
                        ("id", val(activation, "id")),
                        (
                            "digest",
                            Json::Str(codec.sha256_hex(render(a, Style::Canonical).as_bytes())),
                        ),
                    ]))
                })
                .collect(),
        )),
        _ if view.starts_with("execution:") => {
            let id = &view["execution:".len()..];
            nodes(run, "activations")
                .find(|a| text(a, "id") == id)
                .cloned()
                .map(Json::Object)
                .ok_or_else(|| OutputRefusal("Unknown workflow execution".to_string()))
        }
        _ => VIEWS
            .iter()
            .find(|(name, _)| *name == view)
            .map(|(_, key)| val(run, key))
            .ok_or_else(|| OutputRefusal("Unknown workflow detail view".to_string())),
    }
}

fn decode(cursor: &str, identity: &Json, total: usize) -> Option<usize> {
    let bytes = lenient_base64(cursor)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let value = parse(text.strip_prefix('\u{feff}').unwrap_or(text)).ok()?;
    let object = value.as_object()?;
    if object.get("identity")? != identity {
        return None;
    }
    let offset = usize::try_from(object.get("offset")?.as_int()?.to_i64()?).ok()?;
    (offset < total).then_some(offset)
}
