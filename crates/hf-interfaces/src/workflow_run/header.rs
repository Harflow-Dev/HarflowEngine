use hf_application::workflow::ports::DefinitionCodec;
use hf_domain::workflow_run::derive::settling;

use super::{compact::compact, output::*};
use crate::workflow::json_render::ascii_entries_len;

const METADATA: &[&str] = &[
    "finished_at",
    "resumed_at",
    "workflow_id",
    "workflow_builder",
    "kind",
    "settling",
    "workflow_run_id",
    "parent_workflow_run_id",
    "root_workflow_run_id",
];
const PROTECTED: &[&str] = &[
    "task_id",
    "orchestrator_session_owner_run_id",
    "workflow_session_owner_run_id",
    "session_id",
    "parent_task_id",
    "continuation_of_task_id",
    "chain_root_task_id",
    "root_task_id",
    "spawned_by",
    "status",
    "started_at",
    "created_at",
    "updated_at",
    "backend",
    "execution_contract",
    "needs_direct_lookup",
    "sessions",
    "persisted_status",
    "observed_exit",
    "process_identity_state",
    "needs_reconciliation",
    "status_reconciled",
];

/// Build a bounded header from [`super::status::read_document`] and recompute settling.
pub fn run_header(codec: &dyn DefinitionCodec, run: &JsonObject) -> JsonObject {
    let mut result = compact(codec, run);
    result.insert("settling", Json::Bool(settling(run)));
    for key in ["name", "repo_path", "prompt"] {
        result.insert(key, clipped(run, key, 1000));
    }
    result.insert(
        "prompt_truncated",
        Json::Bool(text(run, "prompt").chars().count() > 1000),
    );
    result.insert("backends", backends(run));
    result.insert("decisions", last_decision(run, 500));
    let sessions = map(run, "sessions");
    result.insert(
        "sessions",
        Json::Object(if has(sessions, "orchestrator") {
            object([("orchestrator", clipped(sessions, "orchestrator", 128))])
        } else {
            JsonObject::new()
        }),
    );
    bound(result)
}

fn protected(k: &str) -> bool {
    METADATA.contains(&k) || PROTECTED.contains(&k)
}

fn bound(header: JsonObject) -> JsonObject {
    let mut result = JsonObject::from_entries(
        header
            .iter()
            .map(|(k, v)| {
                let limit = if !protected(k) {
                    200
                } else if !METADATA.contains(&k) {
                    128
                } else {
                    1000
                };
                let value = if k == "workflow_id" {
                    v.clone()
                } else {
                    v.as_str().map_or_else(|| v.clone(), |s| cut(s, limit))
                };
                (k.to_string(), value)
            })
            .collect(),
    );
    for n in [100, 32, 8] {
        if fits(&result) {
            return result;
        }
        result = JsonObject::from_entries(
            result
                .iter()
                .filter(|(k, v)| protected(k) || scalar(v))
                .map(|(k, v)| {
                    (
                        k.to_string(),
                        if protected(k) {
                            v.clone()
                        } else {
                            v.as_str().map_or_else(|| v.clone(), |s| cut(s, n))
                        },
                    )
                })
                .collect(),
        );
    }
    if !fits(&result) {
        result = select(&result, |k, _| protected(k));
    }
    if fits(&result) {
        return result;
    }
    object([
        ("workflow_run_id", clipped(&header, "workflow_run_id", 100)),
        ("status", Json::text("unknown")),
        ("needs_direct_lookup", Json::Bool(true)),
        ("index_blocker", Json::text("header_metadata_budget")),
    ])
}

fn fits(result: &JsonObject) -> bool {
    ascii_entries_len(result.iter()) <= 2048
}
