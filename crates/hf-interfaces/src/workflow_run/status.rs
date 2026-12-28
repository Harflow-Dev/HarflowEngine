use super::output::*;

pub struct LiveAdditions<'a> {
    pub on_demand: Option<&'a JsonObject>,
    pub approval_summary: &'a Json,
    pub waiting: Option<&'a JsonObject>,
    pub checkpoint_id: Option<&'a str>,
    pub interaction: &'a JsonObject,
    pub messages: &'a Json,
}

pub fn status_document(run: &JsonObject, additions: &LiveAdditions<'_>) -> JsonObject {
    let mut result = run.clone();
    if text(run, "kind") != "builder"
        && let Some(view) = additions.on_demand
    {
        merge(&mut result, view);
    }
    result.insert("approval_summary", additions.approval_summary.clone());
    if ["running", "building", "starting", "pending"].contains(&text(run, "status")) {
        for key in [
            "attention_reason",
            "attention_source",
            "input_question",
            "input_question_items",
            "input_decision_id",
            "input_source",
            "optional_review_skip_available",
        ] {
            result.remove(key);
        }
    }
    if (has(run, "dependency_tree") || nodes(run, "activations").any(|a| has(a, "invocation")))
        && let Some(waiting) = additions.waiting
    {
        merge(&mut result, waiting);
        if !terminal(run) && text(run, "status") != "cancelling" {
            apply_waiting(&mut result, run, waiting);
        }
    }
    if let Some(checkpoint) = additions.checkpoint_id
        && result.get("status") == run.get("status")
    {
        result.insert("attention_checkpoint_id", Json::text(checkpoint));
    }
    merge(&mut result, additions.interaction);
    result.insert("messages", additions.messages.clone());
    result
}

fn apply_waiting(result: &mut JsonObject, run: &JsonObject, waiting: &JsonObject) {
    let mut inputs = nodes(waiting, "pending_inputs");
    if let Some(first) = inputs.next() {
        result.insert("status", Json::text("needs_input"));
        for (target, source) in [
            ("input_question", "question"),
            ("input_question_items", "question_items"),
            ("input_decision_id", "decision_id"),
            (
                "optional_review_skip_available",
                "optional_review_skip_available",
            ),
        ] {
            result.insert(target, val(first, source));
        }
        result.insert(
            "input_source",
            obj(["workflow_run_id", "workflow_name", "path"].map(|k| (k, val(first, k)))),
        );
    } else if has(waiting, "pending_attention") && text(run, "status") == "running" {
        result.insert("status", Json::text("needs_attention"));
    }
    let labels: Vec<_> = nodes(waiting, "pending_inputs")
        .chain(nodes(waiting, "pending_attention"))
        .map(label)
        .collect();
    if !labels.is_empty() {
        result.insert(
            "attention_reason",
            Json::Str(format!(
                "{} workflow runs need input or attention: {}",
                labels.len(),
                labels.join(", ")
            )),
        );
    }
}

fn label(row: &JsonObject) -> String {
    let mut label = format!(
        "{} ({})",
        string(&val(row, "workflow_name")),
        string(&val(row, "node_title"))
    );
    if text(row, "kind") == "usage_limit" {
        let candidate = ["backend", "model"]
            .into_iter()
            .filter(|k| has(row, k))
            .map(|k| string(&val(row, k)))
            .collect::<Vec<_>>()
            .join(" / ");
        label.push_str(" [usage_limit");
        if !candidate.is_empty() {
            label.push_str(": ");
            label.push_str(&candidate);
        }
        label.push(']');
    }
    label
}
