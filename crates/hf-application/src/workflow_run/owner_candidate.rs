//! Plans one orchestrator candidate and converges its inherited access.
use super::collect::Item;
use super::owner_contracts::ContractFailure;
use super::ports::{ApprovalPlanner, NativeFacts, NativeOwners, NativeParent};
use super::{network_json, object};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::text;
use hf_domain::workflow::vocab::Freedom;

fn flag(candidate: &JsonObject, key: &str) -> bool {
    candidate.get(key) == Some(&Json::Bool(true))
}

fn static_reason(
    native: Option<&NativeFacts>,
    owner: &JsonObject,
    item: &Item<'_>,
) -> Option<&'static str> {
    let candidate = &item.candidate;
    if text(item.node, "execution_mode") != "prefer_subagent" {
        Some("Node requests Headless execution")
    } else if item.node.contains_key("session_mode")
        && !matches!(text(item.node, "session_mode"), "fresh" | "agent_decides")
    {
        Some("Native child Resume is not certified")
    } else if text(candidate, "backend") != text(owner, "backend") {
        Some("The node harness differs from its owning orchestrator")
    } else if flag(candidate, "caller_approvals") || flag(owner, "caller_approvals") {
        Some(
            "Caller approvals require Headless execution; native approval transport is unsupported",
        )
    } else if flag(candidate, "group_report_output") {
        Some(
            "Group report output requires qualified Headless execution; native children cannot receive this scoped write exception",
        )
    } else if candidate.contains_key("git_https_rewrite") {
        Some(
            "Git environment overrides require Headless execution; native execution inherits its host environment",
        )
    } else if candidate
        .get("allowed_commands")
        .and_then(Json::as_array)
        .is_some_and(|value| !value.is_empty())
    {
        Some(
            "Command grants require Headless execution; native execution does not support allowed_commands",
        )
    } else if candidate
        .get("background_idle_seconds")
        .is_some_and(|value| !value.is_null())
    {
        Some("An independent background idle bound requires Headless execution")
    } else if native.is_none() {
        Some("This harness has no certified native execution adapter")
    } else if item.parallel && native.is_some_and(|facts| !facts.supports_parallel) {
        Some("Parallel native execution is not certified")
    } else {
        None
    }
}

fn requirements<'a, 'b: 'a>(
    items: impl IntoIterator<Item = &'a Item<'b>>,
    network: Option<bool>,
) -> (Freedom, Option<bool>) {
    items
        .into_iter()
        .fold((Freedom::ReadOnly, network), |(freedom, network), item| {
            (freedom.max(item.freedom), network.max(item.network))
        })
}

fn parent(owner: &JsonObject, (freedom, network): (Freedom, Option<bool>)) -> NativeParent<'_> {
    let setting = |key| owner.get(key).filter(|value| !value.is_null());
    NativeParent {
        backend: text(owner, "backend"),
        model: setting("model"),
        reasoning_effort: setting("reasoning_effort"),
        max_turns: setting("max_turns"),
        freedom,
        network,
    }
}

fn compatible(
    natives: &dyn NativeOwners,
    parent: &NativeParent<'_>,
    item: &Item<'_>,
) -> Option<String> {
    match natives.eligible(parent, &item.candidate, item.freedom, item.network) {
        Ok(reason) => reason,
        Err(error) => Some(format!("Native compatibility cannot be verified: {error}")),
    }
}

fn add_approval(
    object: &mut JsonObject,
    approvals: &dyn ApprovalPlanner,
    candidate: &JsonObject,
    freedom: Freedom,
) -> Result<(), ContractFailure> {
    let approval = approvals
        .plan(candidate, freedom)
        .map_err(ContractFailure::Approval)?;
    object.insert("caller_approvals", Json::Bool(approval.enabled));
    object.insert(
        "approval_scope",
        approval.scope.map_or(Json::Null, Json::Str),
    );
    object.insert(
        "approval_transport",
        approval.transport.map_or(Json::Null, Json::Str),
    );
    Ok(())
}

fn execution(outcome: &mut JsonObject, reason: Option<String>) {
    let headless = reason.as_ref().is_some_and(|text| !text.is_empty());
    outcome.insert(
        "execution_kind",
        Json::text(if headless {
            "headless"
        } else {
            "native_subagent"
        }),
    );
    outcome.insert("fallback_reason", reason.map_or(Json::Null, Json::Str));
}

fn outcome(
    item: &Item<'_>,
    approvals: &dyn ApprovalPlanner,
    reason: Option<String>,
) -> Result<JsonObject, ContractFailure> {
    let node_id = text(item.node, "id");
    let title = text(item.node, "title");
    let mut result = object([
        ("workflow_id", Json::text(item.workflow_id)),
        ("node_id", Json::text(node_id)),
        (
            "title",
            Json::text(if title.is_empty() { node_id } else { title }),
        ),
        ("freedom", Json::text(item.freedom.as_str())),
        ("network", network_json(item.network)),
        ("candidate", Json::Object(item.candidate.clone())),
        (
            "candidate_position",
            Json::int(i64::try_from(item.position).unwrap_or(i64::MAX)),
        ),
    ]);
    add_approval(&mut result, approvals, &item.candidate, item.freedom)?;
    execution(&mut result, reason);
    Ok(result)
}

fn converge(
    natives: &dyn NativeOwners,
    owner: &JsonObject,
    items: &[Item<'_>],
    network: Option<bool>,
    accepted: &mut Vec<usize>,
    outcomes: &mut [JsonObject],
) {
    while !accepted.is_empty() {
        let access = requirements(accepted.iter().map(|&index| &items[index]), network);
        let parent = parent(owner, access);
        let before = accepted.len();
        accepted.retain(|&index| {
            let reason =
                compatible(natives, &parent, &items[index]).filter(|text| !text.is_empty());
            if reason.is_none() {
                return true;
            }
            execution(&mut outcomes[index], reason);
            false
        });
        if accepted.len() == before {
            break;
        }
    }
}

pub(super) fn plan_candidate(
    natives: &dyn NativeOwners,
    approvals: &dyn ApprovalPlanner,
    owner: &JsonObject,
    items: &[Item<'_>],
    network: Option<bool>,
) -> Result<JsonObject, ContractFailure> {
    let native = natives.adapter(text(owner, "backend"));
    let mut outcomes = Vec::with_capacity(items.len());
    let mut accepted = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let reason = match static_reason(native.as_ref(), owner, item) {
            Some(reason) => Some(reason.to_string()),
            None => {
                let access = requirements([item], network);
                compatible(natives, &parent(owner, access), item)
            }
        };
        if reason.is_none() {
            accepted.push(index);
        }
        outcomes.push(outcome(item, approvals, reason)?);
    }
    converge(natives, owner, items, network, &mut accepted, &mut outcomes);
    let (freedom, network) = requirements(accepted.iter().map(|&index| &items[index]), network);
    let mut result = JsonObject::new();
    add_approval(&mut result, approvals, owner, freedom)?;
    result.insert("candidate", Json::Object(owner.clone()));
    result.insert("freedom", Json::text(freedom.as_str()));
    result.insert("network", network_json(network));
    let contributing = accepted
        .into_iter()
        .map(|index| {
            let fields = ["workflow_id", "node_id", "candidate", "candidate_position"];
            Json::Object(JsonObject::from_entries(
                fields
                    .into_iter()
                    .filter_map(|key| {
                        outcomes[index]
                            .get(key)
                            .map(|value| (key.to_string(), value.clone()))
                    })
                    .collect(),
            ))
        })
        .collect();
    result.insert(
        "nodes",
        Json::Array(outcomes.into_iter().map(Json::Object).collect()),
    );
    result.insert("contributing_nodes", Json::Array(contributing));
    Ok(result)
}
