//! Documents of the workflow definition commands: Python's key order, `json.dumps` spacing
//! and the error documents of the workflow paths.
use super::{
    dispatch::Outcome,
    read_errors::{ReadPath, describe},
    render,
};
use crate::workflow::{
    json_render::{Style, render_object},
    messages_catalog::catalog_failure_message,
};
use hf_application::workflow::{
    catalog::CatalogFailure, ctl::CtlFailure, diagnostics::report_json,
};
use hf_domain::{
    ctl::{
        identity::{CTL_FORMAT, PRODUCT, PRODUCT_VERSION, WIRE_VERSION},
        state_root::StateRoot,
    },
    workflow::{
        json::{Json, JsonObject},
        refusal::DocumentCode,
    },
};
use serde_json::json;

/// The common fields in Python's order: the payload, then product, format, `v` (already
/// present, so it keeps its place) and product version.
fn stamp(mut payload: JsonObject) -> JsonObject {
    payload.insert("product", Json::text(PRODUCT));
    payload.insert("format", Json::text(CTL_FORMAT));
    payload.insert("v", Json::int(i64::from(WIRE_VERSION)));
    payload.insert("product_version", Json::text(PRODUCT_VERSION));
    payload
}

fn head(key: &str, value: Json) -> JsonObject {
    let mut object = JsonObject::new();
    object.insert("v", Json::int(i64::from(WIRE_VERSION)));
    object.insert(key, value);
    object
}

/// A successful result: the envelope with `--json`, `indent=2` text without.
pub(super) fn success(json: bool, result: Json) -> Outcome {
    let stdout = if json {
        let document = stamp(head("result", result));
        format!("{}\n", render_object(&document, Style::Line))
    } else {
        format!(
            "{}\n",
            crate::workflow::json_render::render(&result, Style::Pretty)
        )
    };
    Outcome {
        stdout,
        ..Outcome::default()
    }
}

pub(super) struct Doc {
    pub code: &'static str,
    pub message: String,
    pub data: Option<Json>,
}

pub(super) fn refused(message: impl Into<String>) -> Doc {
    Doc {
        code: "workflow_error",
        message: message.into(),
        data: None,
    }
}

pub(super) fn error_outcome(json: bool, doc: &Doc) -> Outcome {
    let mut error = JsonObject::new();
    error.insert("code", Json::text(doc.code));
    error.insert("message", Json::text(&doc.message));
    if let Some(data) = &doc.data {
        error.insert("data", data.clone());
    }
    let stdout = if json {
        let document = stamp(head("error", Json::Object(error)));
        format!("{}\n", render_object(&document, Style::Line))
    } else {
        String::new()
    };
    Outcome {
        stdout,
        stderr: format!("harflow-ctl: error: {}\n", doc.message),
        code: 1,
    }
}

fn catalog_doc(failure: &CatalogFailure) -> Doc {
    let message = catalog_failure_message(failure);
    match failure {
        CatalogFailure::Document(refusal) => {
            let code = match refusal.code {
                DocumentCode::Incompatible => "workflow_definition_incompatible",
                DocumentCode::Unavailable => "workflow_definition_unavailable",
            };
            let mut data = JsonObject::new();
            data.insert("name", Json::text(&refusal.name));
            data.insert("code", Json::text(code));
            data.insert(
                "reason",
                Json::text(&crate::workflow::reason_message(&refusal.reason)),
            );
            Doc {
                code,
                message,
                data: Some(Json::Object(data)),
            }
        }
        CatalogFailure::Dependency(refusal) => {
            let mut data = JsonObject::new();
            data.insert(
                "missing_references",
                Json::Array(refusal.missing_references.iter().map(report_json).collect()),
            );
            data.insert(
                "missing_references_truncated",
                Json::Bool(refusal.truncated),
            );
            Doc {
                code: "workflow_error",
                message,
                data: Some(Json::Object(data)),
            }
        }
        _ => refused(message),
    }
}

/// The error document of a failure; `None` for an unknown commit outcome.
pub(super) fn failure_doc(failure: &CtlFailure, root: &StateRoot) -> Option<Doc> {
    Some(match failure {
        CtlFailure::Catalog(failure) => catalog_doc(failure),
        CtlFailure::CatalogLimit {
            max_definitions,
            max_bytes,
        } => refused(format!(
            "Workflow catalog exceeds {max_definitions} definitions or {max_bytes} bytes"
        )),
        CtlFailure::CaseConflict { name, stored } => refused(format!(
            "Workflow name {name} conflicts with existing workflow {stored}"
        )),
        CtlFailure::Read(error) => {
            let doc = describe(error, ReadPath::Managed, root.as_str());
            Doc {
                code: doc.code,
                message: doc.message,
                data: doc.data.as_ref().map(super::workflow_text::from_value),
            }
        }
        CtlFailure::Refused(message) => refused(message.clone()),
        CtlFailure::Unknown(_) => return None,
    })
}

/// A commit with an unknown outcome: exit 3, never retried by the caller. Like the cancel
/// path, the document goes through `render::line`, which sorts its keys; the reference has no
/// unknown outcome to match.
pub(super) fn unknown_outcome(json: bool, message: &str) -> Outcome {
    if json {
        Outcome {
            stdout: render::line(&render::stamp(
                CTL_FORMAT,
                json!({"unknown": {"message": message}}),
            )),
            stderr: String::new(),
            code: 3,
        }
    } else {
        Outcome {
            stdout: String::new(),
            stderr: format!("harflow-ctl: error: {message}\n"),
            code: 3,
        }
    }
}

pub(super) fn failure_outcome(json: bool, failure: &CtlFailure, root: &StateRoot) -> Outcome {
    match failure_doc(failure, root) {
        Some(doc) => error_outcome(json, &doc),
        None => match failure {
            CtlFailure::Unknown(message) => unknown_outcome(json, message),
            _ => error_outcome(json, &refused("Workflow operation failed")),
        },
    }
}
