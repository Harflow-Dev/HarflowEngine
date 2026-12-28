//! Native owner permission contracts pinned into a preview.
use super::collect::{Definitions, candidates, collect, definition as lookup};
use super::object;
use super::owner_candidate::plan_candidate;
use super::ports::{ApprovalPlanner, NativeOwners, RunCodec};
use crate::workflow::identity::workflow_identity;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::{DependencyTree, text};

const VERSION: &str = "native_owner_contract_v1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContractFailure {
    Cycle,
    MissingDependency(String),
    ImplementationReadOnly,
    Approval(String),
    Version,
    Hash,
    MissingCandidate,
    Malformed,
}

pub fn plan_owner_contracts(
    codec: &dyn RunCodec,
    natives: &dyn NativeOwners,
    approvals: &dyn ApprovalPlanner,
    definition: &JsonObject,
    tree: &DependencyTree,
    network: Option<bool>,
) -> Result<JsonObject, ContractFailure> {
    let root_id = workflow_identity(codec, definition);
    let mut definitions: Definitions<'_> = tree
        .workflows
        .iter()
        .map(|(id, entry)| (id.as_str(), &entry.definition))
        .collect();
    definitions.insert(&root_id, definition);
    let mut owners = JsonObject::new();
    let mut pending = vec![root_id.as_str()];
    while let Some(id) = pending.pop() {
        if owners.contains_key(id) {
            continue;
        }
        let current = lookup(&definitions, id)?;
        let collected = collect(id, &definitions, network)?;
        let config = current
            .get("orchestrator")
            .and_then(Json::as_object)
            .ok_or(ContractFailure::Malformed)?;
        let mut plans = JsonObject::new();
        for candidate in candidates(config) {
            let plan = plan_candidate(natives, approvals, candidate, &collected.items, network)?;
            plans.insert(&codec.candidate_key(candidate), Json::Object(plan));
        }
        owners.insert(
            id,
            Json::Object(object([
                ("workflow_id", Json::text(id)),
                ("name", Json::text(text(current, "name"))),
                ("candidates", Json::Object(plans)),
            ])),
        );
        pending.extend(collected.children.into_iter().rev());
    }
    let mut result = object([
        ("version", Json::text(VERSION)),
        ("root_workflow_id", Json::text(&root_id)),
        ("owners", Json::Object(owners)),
    ]);
    result.insert("contract_hash", Json::Str(codec.definition_sha256(&result)));
    Ok(result)
}

pub fn orchestrator_contract(
    codec: &dyn RunCodec,
    definition: &JsonObject,
    contracts: &JsonObject,
) -> Result<JsonObject, ContractFailure> {
    if text(contracts, "version") != VERSION {
        return Err(ContractFailure::Version);
    }
    let mut unsigned = contracts.clone();
    unsigned.remove("contract_hash");
    if text(contracts, "contract_hash") != codec.definition_sha256(&unsigned) {
        return Err(ContractFailure::Hash);
    }
    let candidate = definition
        .get("orchestrator")
        .and_then(Json::as_object)
        .ok_or(ContractFailure::Malformed)?;
    let plan = contracts
        .get("owners")
        .and_then(Json::as_object)
        .and_then(|owners| owners.get(text(contracts, "root_workflow_id")))
        .and_then(Json::as_object)
        .and_then(|owner| owner.get("candidates"))
        .and_then(Json::as_object)
        .and_then(|plans| plans.get(&codec.candidate_key(candidate)))
        .and_then(Json::as_object);
    plan.cloned().ok_or(ContractFailure::MissingCandidate)
}
