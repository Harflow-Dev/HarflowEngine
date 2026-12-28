//! Full dependency tree for canonical preview hashing, including pinned definitions.
use super::object;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::workflow::tree::DependencyTree;

pub(super) fn tree_json(tree: &DependencyTree) -> Json {
    let workflows = tree.workflows.iter().map(|(id, entry)| {
        (
            id.clone(),
            Json::Object(object([
                ("name", Json::text(&entry.name)),
                ("revision", entry.revision.clone()),
                ("definition_sha256", Json::text(&entry.definition_sha256)),
                ("definition", Json::Object(entry.definition.clone())),
            ])),
        )
    });
    let edges = tree.edges.iter().map(|edge| {
        Json::Object(object([
            ("from", Json::text(&edge.from)),
            ("node_id", Json::text(&edge.node_id)),
            ("to", Json::text(&edge.to)),
            ("orchestrator_mode", Json::text(&edge.orchestrator_mode)),
        ]))
    });
    let access = tree.access.iter().map(|(id, access)| {
        (
            id.clone(),
            Json::Object(object([
                ("max_freedom", Json::text(access.max_freedom.as_str())),
                ("network", Json::Bool(access.network)),
                ("backends", Json::texts(&access.backends)),
                (
                    "depth",
                    Json::int(i64::try_from(access.depth).unwrap_or(i64::MAX)),
                ),
            ])),
        )
    });
    Json::Object(object([
        ("root_workflow_id", Json::text(&tree.root_workflow_id)),
        (
            "workflows",
            Json::Object(JsonObject::from_entries(workflows.collect())),
        ),
        ("edges", Json::Array(edges.collect())),
        (
            "access",
            Json::Object(JsonObject::from_entries(access.collect())),
        ),
    ]))
}
