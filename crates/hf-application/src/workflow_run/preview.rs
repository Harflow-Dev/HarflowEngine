//! Read-only preview of one pinned workflow launch.
use super::owner_contracts::{ContractFailure, orchestrator_contract, plan_owner_contracts};
use super::ports::{ApprovalPlanner, NativeOwners, RunCodec};
use super::tree_json::tree_json;
use super::{network_json, object};
use crate::workflow::snapshot::PinnedSnapshot;
use crate::workflow::snapshot_scopes::{ResourceScopeFailure, validate_tree_scopes};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::{DependencyTree, nodes};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreviewFailure {
    Contract(ContractFailure),
    Scope(ResourceScopeFailure),
    WorktreeReadOnly,
}

pub struct PreviewInput<'a> {
    pub name: &'a str,
    pub snapshot: &'a PinnedSnapshot,
    pub resolved_repo: &'a str,
    pub network: Option<bool>,
    pub worktree: Option<&'a JsonObject>,
}

pub fn worktree_allowed(tree: &DependencyTree) -> bool {
    tree.workflows.iter().any(|(_, entry)| {
        nodes(&entry.definition, "nodes")
            .chain(nodes(&entry.definition, "on_demand_nodes"))
            .any(|node| {
                let kind = node.get("type");
                let freedom = node.get("freedom");
                (kind.is_none() || kind.and_then(Json::as_str) == Some("agent"))
                    && freedom.is_some()
                    && freedom.and_then(Json::as_str) != Some("read_only")
            })
    })
}

pub fn preview(
    codec: &dyn RunCodec,
    natives: &dyn NativeOwners,
    approvals: &dyn ApprovalPlanner,
    input: PreviewInput<'_>,
) -> Result<JsonObject, PreviewFailure> {
    let definition = input.snapshot.definition();
    let tree = input.snapshot.dependency_tree();
    let contracts =
        plan_owner_contracts(codec, natives, approvals, definition, tree, input.network)
            .map_err(PreviewFailure::Contract)?;
    validate_tree_scopes(tree).map_err(PreviewFailure::Scope)?;
    if input.worktree.is_some() && !worktree_allowed(tree) {
        return Err(PreviewFailure::WorktreeReadOnly);
    }
    let mut hash_input = object([
        ("definition", Json::Object(definition.clone())),
        ("dependency_tree", tree_json(tree)),
        ("repo_path", Json::text(input.resolved_repo)),
        ("network", network_json(input.network)),
        ("owner_contracts", Json::Object(contracts.clone())),
    ]);
    let worktree = input.worktree.cloned().map_or(Json::Null, Json::Object);
    if input.worktree.is_some() {
        hash_input.insert("worktree", worktree.clone());
    }
    let preview_hash = codec.definition_sha256(&hash_input);
    let effective =
        orchestrator_contract(codec, definition, &contracts).map_err(PreviewFailure::Contract)?;
    Ok(object([
        ("name", Json::text(input.name)),
        (
            "definition_hash",
            Json::Str(codec.definition_sha256(definition)),
        ),
        ("preview_hash", Json::Str(preview_hash)),
        (
            "resources",
            definition
                .get("resources")
                .cloned()
                .unwrap_or_else(|| Json::Array(Vec::new())),
        ),
        ("worktree", worktree),
        ("owner_contracts", Json::Object(contracts)),
        ("effective_owner_contract", Json::Object(effective)),
        (
            "disclosure",
            Json::text(
                "The orchestrator receives these permissions so its native children can perform their work.",
            ),
        ),
    ]))
}
