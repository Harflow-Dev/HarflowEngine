use super::output::*;
use hf_domain::workflow_run::status::ACTIVE_EXECUTIONS;

pub(super) fn clipped_array(o: &JsonObject, key: &str, limit: usize) -> Json {
    if let Some(value) = o.get(key).and_then(Json::as_str) {
        return Json::Array(
            value
                .chars()
                .take(limit)
                .map(|ch| Json::Str(ch.to_string()))
                .collect(),
        );
    }
    Json::Array(
        arr(o, key)
            .iter()
            .take(limit)
            .map(|v| cut(&string(v), 100))
            .collect(),
    )
}

fn blockers(wait: &JsonObject) -> Json {
    Json::Array(
        nodes(wait, "blocked_by")
            .take(16)
            .map(|row| {
                obj([
                    ("name", clipped(row, "name", 64)),
                    ("holder_task_ids", clipped_array(row, "holder_task_ids", 8)),
                    (
                        "holder_workflow_run_ids",
                        clipped_array(row, "holder_workflow_run_ids", 8),
                    ),
                    ("since", clipped(row, "since", 100)),
                ])
            })
            .collect(),
    )
}

pub(super) fn active(a: &JsonObject) -> bool {
    ACTIVE_EXECUTIONS.contains(&text(a, "status"))
}

pub(super) fn waits(run: &JsonObject, limit: usize) -> Json {
    Json::Array(
        nodes(run, "activations")
            .filter(|a| active(a))
            .filter_map(|a| {
                let attempt = map(a, "resource_attempt");
                if has(attempt, "released")
                    || !["queued", "granted"].contains(&text(attempt, "state"))
                {
                    return None;
                }
                let mut row = object([("execution_id", val(a, "id"))]);
                merge(
                    &mut row,
                    &select(attempt, |k, _| {
                        ["id", "names", "state", "reservation_id"].contains(&k)
                    }),
                );
                row.insert("blocked_by", blockers(map(a, "resource_wait")));
                Some(Json::Object(row))
            })
            .take(limit)
            .collect(),
    )
}

pub(super) fn resources(run: &JsonObject, result: &mut JsonObject) {
    if let Some(wait) = run.get("checkout_wait").and_then(Json::as_object) {
        let owner = map(wait, "owner");
        result.insert(
            "checkout_wait",
            obj([
                ("reason", clipped(wait, "reason", 300)),
                ("repo_path", clipped(wait, "repo_path", 300)),
                (
                    "owner",
                    obj(["workflow_run_id", "task_id"].map(|k| (k, clipped(owner, k, 100)))),
                ),
            ]),
        );
    }
    for field in ["resources", "worktree", "resource_wait"] {
        if let Some(value) = run.get(field).and_then(Json::as_object) {
            let mut row = select(value, |k, _| {
                [
                    "names",
                    "state",
                    "reservation_id",
                    "path",
                    "source_repo_path",
                    "branch",
                    "detached",
                    "base_ref",
                    "base_commit",
                    "wait_started_at",
                    "deadline_at",
                    "position",
                ]
                .contains(&k)
            });
            if field == "resource_wait" {
                row.insert("blocked_by", blockers(value));
            }
            result.insert(field, Json::Object(row));
        }
    }
    result.insert("resource_waits", waits(run, 8));
    result.insert(
        "resource_held_waiting_for_slot",
        Json::Bool(
            nodes(run, "activations")
                .any(|a| active(a) && has(a, "resource_held_waiting_for_slot")),
        ),
    );
}

pub(super) fn executions(run: &JsonObject, result: &mut JsonObject) {
    let activations = || nodes(run, "activations");
    result.insert(
        "current_stage",
        Json::Array(
            activations()
                .filter(|a| active(a))
                .take(8)
                .map(|a| {
                    obj([
                        ("execution_id", clipped(a, "id", 100)),
                        ("node_id", clipped(a, "node_id", 100)),
                        ("role", clipped(a, "role", 100)),
                        ("status", clipped(a, "status", 100)),
                    ])
                })
                .collect(),
        ),
    );
    let invocations: Vec<_> = activations()
        .filter(|a| has(a, "invocation"))
        .take(8)
        .map(|a| {
            let invocation = map(a, "invocation");
            let outcome = map(map(map(a, "node_result"), "result"), "child_outcome");
            obj([
                ("execution_id", clipped(a, "id", 100)),
                (
                    "child_workflow_run_id",
                    clipped(invocation, "child_workflow_run_id", 100),
                ),
                ("stage", clipped(invocation, "stage", 40)),
                ("child_outcome_kind", clipped(outcome, "kind", 40)),
            ])
        })
        .collect();
    if !invocations.is_empty() {
        result.insert("child_invocations", Json::Array(invocations));
    }
    let errors: Vec<_> = activations().filter(|a| has(a, "result_error")).collect();
    result.insert(
        "decision_errors",
        Json::Array(
            errors[errors.len().saturating_sub(3)..]
                .iter()
                .map(|a| {
                    let diag = map(a, "decision_diagnostic");
                    obj([
                        ("execution_id", val(a, "id")),
                        (
                            "decision_id",
                            diag.get("decision_id")
                                .cloned()
                                .unwrap_or_else(|| val(a, "decision_id")),
                        ),
                        ("error", clipped(a, "result_error", 1000)),
                        (
                            "diagnostic",
                            obj(["attempt", "category", "field_path", "field", "path"]
                                .map(|k| (k, clipped(diag, k, 100)))),
                        ),
                    ])
                })
                .collect(),
        ),
    );
}
