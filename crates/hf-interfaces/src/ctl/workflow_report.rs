//! The validate report of `workflow-validate`: Python's key order and value forms.
use crate::workflow::messages::failure_message;
use hf_application::workflow::{
    ctl::ValidationReport, diagnostics::report_json, validate::WorkflowFailure,
};
use hf_domain::workflow::{
    json::{Json, JsonObject},
    tree::DependencyTree,
};

fn tree_json(tree: &DependencyTree) -> Json {
    let mut workflows = JsonObject::new();
    for (id, entry) in &tree.workflows {
        let mut item = JsonObject::new();
        item.insert("name", Json::text(&entry.name));
        item.insert("revision", entry.revision.clone());
        item.insert("definition_sha256", Json::text(&entry.definition_sha256));
        workflows.insert(id, Json::Object(item));
    }
    let edges = tree.edges.iter().map(|edge| {
        let mut item = JsonObject::new();
        item.insert("from", Json::text(&edge.from));
        item.insert("node_id", Json::text(&edge.node_id));
        item.insert("to", Json::text(&edge.to));
        item.insert("orchestrator_mode", Json::text(&edge.orchestrator_mode));
        Json::Object(item)
    });
    let mut access = JsonObject::new();
    for (id, summary) in &tree.access {
        let mut item = JsonObject::new();
        item.insert("max_freedom", Json::text(summary.max_freedom.as_str()));
        item.insert("network", Json::Bool(summary.network));
        item.insert("backends", Json::texts(&summary.backends));
        item.insert(
            "depth",
            Json::int(i64::try_from(summary.depth).unwrap_or(i64::MAX)),
        );
        access.insert(id, Json::Object(item));
    }
    let mut object = JsonObject::new();
    object.insert("root_workflow_id", Json::text(&tree.root_workflow_id));
    object.insert("workflows", Json::Object(workflows));
    object.insert("edges", Json::Array(edges.collect()));
    object.insert("access", Json::Object(access));
    Json::Object(object)
}

/// The result of a validation that reached the report, in Python's key order.
pub(super) fn report_result(report: &ValidationReport) -> Json {
    let mut result = JsonObject::new();
    if let Some(refusal) = &report.unresolved {
        result.insert(
            "missing_references",
            Json::Array(refusal.missing_references.iter().map(report_json).collect()),
        );
        result.insert(
            "missing_references_truncated",
            Json::Bool(refusal.truncated),
        );
    }
    result.insert("warnings", Json::texts(&report.warnings));
    result.insert("valid", Json::Bool(report.unresolved.is_none()));
    result.insert(
        "native_subagents_available",
        Json::Bool(report.native_subagents_available),
    );
    result.insert("definition", Json::Object(report.definition.clone()));
    if let Some(tree) = &report.dependencies {
        result.insert("dependencies", tree_json(tree));
    }
    if let Some(refusal) = &report.unresolved {
        result.insert(
            "error",
            Json::text(&crate::workflow::messages::message(&refusal.refusal)),
        );
    }
    Json::Object(result)
}

/// A definition that failed validation: `valid: false` and the refusal text.
pub(super) fn invalid_result(failure: &WorkflowFailure) -> Json {
    let mut result = JsonObject::new();
    result.insert("valid", Json::Bool(false));
    result.insert("error", Json::text(&failure_message(failure)));
    Json::Object(result)
}
