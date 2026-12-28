//! Initial root workflow document at the pre-anchor publication boundary.

use crate::workflow::{
    json::{Json, JsonObject},
    tree::{nodes, text},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionOwner {
    Caller,
    Monitor,
}

impl InteractionOwner {
    fn as_str(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Monitor => "monitor",
        }
    }
}

/// Qualified launch inputs. The repository path is already resolved and the
/// dependency tree already contains the pinned launch definitions.
pub struct InitialRun<'a> {
    pub run_id: &'a str,
    pub definition: &'a JsonObject,
    pub definition_hash: &'a str,
    pub prompt: &'a str,
    pub repo_path: &'a str,
    pub network: Option<bool>,
    pub now: f64,
    pub dependency_tree: &'a JsonObject,
    pub owner_contracts: &'a JsonObject,
    pub goal: Option<&'a str>,
    pub worktree: Option<&'a JsonObject>,
    pub interaction_caller: &'a JsonObject,
    pub interaction_owner: InteractionOwner,
    pub preview_hash: &'a str,
}

fn empty_array() -> Json {
    Json::Array(Vec::new())
}

fn empty_object() -> Json {
    Json::Object(JsonObject::new())
}

fn steering(owner: InteractionOwner) -> Json {
    let mut ledger = JsonObject::new();
    ledger.insert("schema_version", Json::int(1));
    ledger.insert("control_revision", Json::int(1));
    ledger.insert("checkpoint_revision", Json::int(1));
    ledger.insert("sequence", Json::int(0));
    ledger.insert("episodes", empty_array());
    ledger.insert("requests", empty_object());
    ledger.insert("turns", empty_array());
    ledger.insert("commits", empty_array());
    ledger.insert("history", empty_array());
    ledger.insert("owner", Json::text(owner.as_str()));
    Json::Object(ledger)
}

fn prefer_native(definition: &JsonObject) -> bool {
    nodes(definition, "nodes")
        .chain(nodes(definition, "on_demand_nodes"))
        .any(|node| text(node, "execution_mode") == "prefer_subagent")
}

fn scheduling_policy(input: &InitialRun<'_>) -> &'static str {
    let mut definitions = input
        .dependency_tree
        .get("workflows")
        .and_then(Json::as_object)
        .into_iter()
        .flat_map(|workflows| workflows.iter())
        .filter_map(|(_, entry)| entry.as_object()?.get("definition")?.as_object());
    if prefer_native(input.definition) || definitions.any(prefer_native) {
        "native_workers_plus_control_v1"
    } else {
        "legacy"
    }
}

fn initial_fields(input: &InitialRun<'_>) -> JsonObject {
    let mut run = JsonObject::new();
    run.insert("workflow_run_id", Json::text(input.run_id));
    run.insert("kind", Json::text("workflow"));
    run.insert("name", Json::text(text(input.definition, "name")));
    run.insert("definition", Json::Object(input.definition.clone()));
    run.insert(
        "revision",
        input
            .definition
            .get("revision")
            .cloned()
            .unwrap_or_else(|| Json::int(0)),
    );
    run.insert("prompt", Json::text(input.prompt));
    run.insert("repo_path", Json::text(input.repo_path));
    run.insert("freedom", Json::text("unrestricted"));
    run.insert("network", input.network.map_or(Json::Null, Json::Bool));
    run.insert("status", Json::text("starting"));
    run.insert("finished_at", Json::Null);
    run.insert("finished_at_sequence", Json::int(1));
    run.insert("created_at", Json::Float(input.now));
    run.insert("updated_at", Json::Float(input.now));
    run.insert("sequence", Json::int(1));
    run.insert("transitions", Json::int(0));
    run.insert("activations", empty_array());
    run.insert("decisions", empty_array());
    run.insert("sessions", empty_object());
    run.insert("suppressed_candidates", empty_array());
    run.insert("pending", empty_array());
    run.insert("joins", empty_object());
    run.insert("instructions", Json::text(""));
    run.insert("attempt_grants", empty_object());
    run.insert("supervisor_pid", Json::Null);
    run
}

fn launch_context(run: &mut JsonObject, input: &InitialRun<'_>) {
    if let Some(tree) = input.worktree {
        run.insert("worktree", Json::Object(tree.clone()));
        run.insert(
            "source_repo_path",
            Json::text(text(tree, "source_repo_path")),
        );
    }
    if let Some(goal) = input.goal {
        let mut record = JsonObject::new();
        record.insert("revision", Json::int(1));
        record.insert("goal", Json::text(goal));
        record.insert("created_at", Json::Float(input.now));
        run.insert("goal", Json::text(goal));
        run.insert("goal_revision", Json::int(1));
        run.insert(
            "goal_history",
            Json::Array(Vec::from([Json::Object(record)])),
        );
        run.insert("goal_assessment", Json::Null);
    }
}

pub fn initial_run(input: InitialRun<'_>) -> JsonObject {
    let mut run = initial_fields(&input);
    launch_context(&mut run, &input);
    run.insert(
        "interaction_caller",
        Json::Object(input.interaction_caller.clone()),
    );
    run.insert("interaction_epoch", Json::int(1));
    run.insert("steering", steering(input.interaction_owner));
    run.insert("permission_policy", Json::text("saved_node"));
    run.insert("definition_hash", Json::text(input.definition_hash));
    run.insert("scheduling_policy", Json::text(scheduling_policy(&input)));
    run.insert(
        "owner_contracts",
        Json::Object(input.owner_contracts.clone()),
    );
    run.insert("tasks", empty_array());
    run.insert("execution_contract", Json::text("delegation"));
    run.insert("runner_policy", Json::text("guided"));
    run.insert("execution_policy", Json::text("visit"));
    run.insert("retry_counts", empty_object());
    run.insert("retry_grants", empty_object());
    run.insert(
        "dependency_tree",
        Json::Object(input.dependency_tree.clone()),
    );
    run.insert(
        "interaction_owner",
        Json::text(input.interaction_owner.as_str()),
    );
    run.insert("preview_hash", Json::text(input.preview_hash));
    run
}
