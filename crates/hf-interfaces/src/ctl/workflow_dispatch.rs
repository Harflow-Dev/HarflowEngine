//! Runs the workflow definition commands and renders their outcomes.
use super::{
    cli::WorkflowArgs,
    dispatch::{CtlServices, Outcome},
    workflow_docs::{Doc, error_outcome, failure_outcome, refused, success},
    workflow_report::{invalid_result, report_result},
    workflow_text::parse_message,
};
use crate::workflow::{json_text, messages_catalog::deletion_notice};
use hf_application::workflow::{
    ctl::{CtlFailure, Validation},
    save::SaveExpectations,
};
use hf_domain::{
    ctl::{py_int::PyInt, state_root::StateRoot},
    workflow::json::{Json, JsonInt, JsonObject},
};

/// Reads and parses the definition input; an unreadable or malformed one is a refusal.
fn definition(services: &dyn CtlServices, source: &str) -> Result<Json, Doc> {
    let text = services.workflow_input(source).map_err(refused)?;
    json_text::parse(&text).map_err(|error| refused(parse_message(error, &text)))
}

fn expectation(value: &Option<PyInt>) -> Option<JsonInt> {
    value
        .as_ref()
        .and_then(|number| JsonInt::parse(number.negative, &number.digits))
}

pub(super) fn run(services: &dyn CtlServices, args: &WorkflowArgs) -> Outcome {
    let json = match args {
        WorkflowArgs::Validate { json, .. }
        | WorkflowArgs::List { json }
        | WorkflowArgs::Get { json, .. }
        | WorkflowArgs::Save { json, .. }
        | WorkflowArgs::Delete { json, .. } => *json,
    };
    let Ok(root) = services.resolve_state_root() else {
        return error_outcome(json, &refused("Invalid state root."));
    };
    match execute(services, &root, args) {
        Ok(result) => success(json, result),
        Err(Failed::Input(doc)) => error_outcome(json, &doc),
        Err(Failed::Ctl(failure)) => failure_outcome(json, &failure, &root),
    }
}

enum Failed {
    Input(Doc),
    Ctl(CtlFailure),
}

impl From<Doc> for Failed {
    fn from(doc: Doc) -> Self {
        Self::Input(doc)
    }
}

impl From<CtlFailure> for Failed {
    fn from(failure: CtlFailure) -> Self {
        Self::Ctl(failure)
    }
}

fn object_of(value: Json) -> Result<JsonObject, Failed> {
    match value {
        Json::Object(object) => Ok(object),
        _ => Err(refused("Workflow definition must be an object").into()),
    }
}

fn execute(
    services: &dyn CtlServices,
    root: &StateRoot,
    args: &WorkflowArgs,
) -> Result<Json, Failed> {
    match args {
        WorkflowArgs::Validate {
            definition: source, ..
        } => {
            let value = definition(services, source)?;
            Ok(match services.workflow_validate(root, &value)? {
                Validation::Invalid(failure) => invalid_result(&failure),
                Validation::Report(report) => report_result(&report),
            })
        }
        WorkflowArgs::List { .. } => {
            let definitions = services.workflow_list(root)?;
            let mut result = JsonObject::new();
            result.insert(
                "workflows",
                Json::Array(definitions.into_iter().map(Json::Object).collect()),
            );
            Ok(Json::Object(result))
        }
        WorkflowArgs::Get { name, .. } => Ok(Json::Object(services.workflow_get(root, name)?)),
        WorkflowArgs::Save {
            name,
            definition: source,
            expected_revision,
            expected_workflow_id,
            ..
        } => {
            let value = object_of(definition(services, source)?)?;
            let expected = SaveExpectations {
                revision: expectation(expected_revision),
                workflow_id: expected_workflow_id.clone(),
            };
            let saved = services.workflow_save(root, name, &value, &expected)?;
            Ok(Json::Object(saved))
        }
        WorkflowArgs::Delete { name, .. } => {
            let deleted = services.workflow_delete(root, name)?;
            let mut result = JsonObject::new();
            result.insert("deleted", Json::text(&deleted.deleted));
            if let Some(notice) = deletion_notice(&deleted) {
                result.insert("referenced_by", Json::texts(&deleted.referenced_by));
                result.insert("notice", Json::text(&notice));
            }
            Ok(Json::Object(result))
        }
    }
}
