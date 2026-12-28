//! Collects one owner's agents and child boundaries in definition order.
use super::owner_contracts::ContractFailure;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::{nodes, text};
use hf_domain::workflow::vocab::{Freedom, Role};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Definitions<'a> = BTreeMap<&'a str, &'a JsonObject>;

pub(super) struct Item<'a> {
    pub workflow_id: &'a str,
    pub node: &'a JsonObject,
    pub candidate: JsonObject,
    pub position: usize,
    pub parallel: bool,
    pub freedom: Freedom,
    pub network: Option<bool>,
}

pub(super) fn candidates(config: &JsonObject) -> impl Iterator<Item = &JsonObject> {
    std::iter::once(config).chain(nodes(config, "fallbacks"))
}

fn agent_items<'a>(
    ident: &'a str,
    node: &'a JsonObject,
    parallel: bool,
    network: Option<bool>,
) -> Result<impl Iterator<Item = Item<'a>>, ContractFailure> {
    let agent = node
        .get("agent")
        .and_then(Json::as_object)
        .ok_or(ContractFailure::Malformed)?;
    let role = Role::parse(text(node, "role")).unwrap_or(Role::Task);
    let freedom = Freedom::parse(text(node, "freedom")).unwrap_or(role.default_freedom());
    if role == Role::Implementation && freedom == Freedom::ReadOnly {
        return Err(ContractFailure::ImplementationReadOnly);
    }
    let network = match (network, node.get("network")) {
        (Some(false), _) => Some(false),
        (_, Some(value)) => value.as_bool(),
        (_, None) => network,
    };
    Ok(candidates(agent)
        .enumerate()
        .map(move |(position, candidate)| {
            let mut candidate = candidate.clone();
            candidate.remove("fallbacks");
            Item {
                workflow_id: ident,
                node,
                candidate,
                position,
                parallel,
                freedom,
                network,
            }
        }))
}

enum Action<'a> {
    Enter(&'a str),
    Leave(&'a str),
    Node(&'a str, &'a JsonObject, bool, bool),
}

pub(super) struct Collected<'a> {
    pub items: Vec<Item<'a>>,
    pub children: Vec<&'a str>,
}

pub(super) fn collect<'a>(
    root: &'a str,
    definitions: &Definitions<'a>,
    network: Option<bool>,
) -> Result<Collected<'a>, ContractFailure> {
    let mut seen = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut pending = vec![Action::Enter(root)];
    let mut output = Collected {
        items: Vec::new(),
        children: Vec::new(),
    };
    while let Some(action) = pending.pop() {
        match action {
            Action::Enter(id) => {
                if active.contains(id) {
                    return Err(ContractFailure::Cycle);
                }
                if !seen.insert(id) {
                    continue;
                }
                active.insert(id);
                let current = definition(definitions, id)?;
                let parallel =
                    nodes(current, "nodes").any(|node| text(node, "type") == "parallel_start");
                pending.push(Action::Leave(id));
                let actions: Vec<_> = nodes(current, "nodes")
                    .map(|node| (node, false))
                    .chain(nodes(current, "on_demand_nodes").map(|node| (node, true)))
                    .map(|(node, on_demand)| Action::Node(id, node, on_demand, parallel))
                    .collect();
                pending.extend(actions.into_iter().rev());
            }
            Action::Leave(id) => {
                active.remove(id);
            }
            Action::Node(id, node, on_demand, parallel) => {
                if on_demand || text(node, "type") == "agent" {
                    output
                        .items
                        .extend(agent_items(id, node, parallel, network)?);
                } else if text(node, "type") == "workflow" {
                    let target = node
                        .get("workflow_ref")
                        .and_then(Json::as_object)
                        .map_or("", |reference| text(reference, "workflow_id"));
                    definition(definitions, target)?;
                    if text(node, "orchestrator_mode") == "current" {
                        pending.push(Action::Enter(target));
                    } else {
                        output.children.push(target);
                    }
                }
            }
        }
    }
    Ok(output)
}

pub(super) fn definition<'a>(
    definitions: &Definitions<'a>,
    id: &str,
) -> Result<&'a JsonObject, ContractFailure> {
    definitions
        .get(id)
        .copied()
        .ok_or_else(|| ContractFailure::MissingDependency(id.to_string()))
}
