//! Task control rendering; durable request acknowledgement never claims process stop.
use super::{
    dispatch::{CtlServices, Outcome},
    read_errors::{self, ErrorDoc, ReadPath},
    render,
};
use hf_application::ctl::{
    task_control::{CancelReply, ControlFailure},
    task_reads::{ReadError, Resolution, missing_resolution},
};
use hf_domain::{ctl::identity::CTL_FORMAT, task_lifecycle::CancelRequestOutcome};
use serde_json::{Value, json};

fn error(root: &str, failure: ControlFailure, resume: bool, json_mode: bool) -> Outcome {
    let doc = match failure {
        ControlFailure::Unknown(message) => {
            return Outcome {
                stdout: if json_mode {
                    render::line(&render::stamp(
                        CTL_FORMAT,
                        json!({"unknown":{"message":message}}),
                    ))
                } else {
                    String::new()
                },
                stderr: if json_mode {
                    String::new()
                } else {
                    format!("harflow-ctl: error: {message}\n")
                },
                code: 3,
            };
        }
        ControlFailure::Refused(message) => ErrorDoc::new(
            if resume {
                "nested_dispatch_refused"
            } else {
                "invalid_params"
            },
            message,
        ),
        ControlFailure::InvalidParams(message) => ErrorDoc::new("invalid_params", message),
        ControlFailure::Read(failure) => {
            let mut doc = read_errors::describe(&failure, ReadPath::Managed, root);
            if !resume
                && let ReadError::Resolution(Resolution::Unknown {
                    input,
                    reason: None,
                }) = &failure
                && hf_domain::task_read::TaskId::new(input.clone()).is_ok_and(|id| id.canonical())
            {
                doc = ErrorDoc::new("unknown_task", format!("unknown task_id: {input}"));
            }
            if resume && doc.code == "unknown_task" {
                doc.code = "invalid_params";
            }
            doc
        }
    };
    Outcome {
        stdout: if json_mode {
            render::line(&render::stamp(CTL_FORMAT, json!({"error":doc.object()})))
        } else {
            String::new()
        },
        stderr: format!("harflow-ctl: error: {}\n", doc.message),
        code: 1,
    }
}
fn cancelled(services: &dyn CtlServices, reply: CancelReply) -> Result<Value, ControlFailure> {
    let (status, intent, settled) = match reply.outcome {
        CancelRequestOutcome::Requested(request) => (
            "running".to_owned(),
            Some(json!({"sequence":1,"state":"requested","accepted_at":request.requested_at})),
            false,
        ),
        CancelRequestOutcome::AlreadyRequested(request) => (
            "running".to_owned(),
            Some(
                json!({"sequence":1,"state":"already_requested","accepted_at":request.requested_at}),
            ),
            false,
        ),
        CancelRequestOutcome::Recorded { intent, status } => {
            let settled = hf_domain::ctl::caller::TERMINAL_STATUSES.contains(&status.as_str());
            (
                status,
                Some(
                    json!({"sequence":intent.sequence,"state":"recorded","accepted_at":intent.accepted_at}),
                ),
                settled,
            )
        }
        CancelRequestOutcome::AlreadyTerminal { status } => (status, None, true),
        CancelRequestOutcome::UnknownTask => {
            return Err(ReadError::Resolution(missing_resolution(&reply.target.id)).into());
        }
    };
    let bytes = crate::task_runtime::cancel_response(
        &reply.target.id,
        &status,
        &reply.observed_at,
        settled,
    )
    .map_err(|_| {
        ControlFailure::InvalidParams("Cancellation response cannot be represented.".into())
    })?;
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        ControlFailure::InvalidParams("Cancellation response cannot be represented.".into())
    })?;
    if let Some(intent) = intent {
        value["result"]["cancel_intent"] = intent;
    }
    // The report is a sibling of `cascade`: a truthy `cascade.survivors` reads as an
    // unsettled cascade to existing consumers, and the cascade body is unchanged.
    let terminal = hf_domain::ctl::caller::TERMINAL_STATUSES.contains(&status.as_str());
    if let Some(binding) = &reply.reporting {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        if let Some(report) = services.survivor_report(binding, terminal, deadline) {
            value["result"]["survivors"] = report;
        }
    }
    if let Some(input) = reply.target.resolved_from {
        value["result"]["resolved_from"] =
            json!({"input":input,"task_id":reply.target.id.as_str()});
    }
    Ok(value)
}
pub(super) fn cancel(services: &dyn CtlServices, raw: &str, json_mode: bool) -> Outcome {
    let root = match services.resolve_state_root() {
        Ok(root) => root,
        Err(_) => {
            return error(
                "",
                ControlFailure::InvalidParams("Invalid state root.".into()),
                false,
                json_mode,
            );
        }
    };
    match services
        .cancel_task(&root, raw)
        .and_then(|reply| cancelled(services, reply))
    {
        Ok(doc) => Outcome {
            stdout: if json_mode {
                render::line(&doc)
            } else {
                format!(
                    "{}: {}\n",
                    doc["result"]["task_id"].as_str().unwrap_or(raw),
                    doc["result"]["status"].as_str().unwrap_or("unknown")
                )
            },
            stderr: String::new(),
            code: 0,
        },
        Err(failure) => error(root.as_str(), failure, false, json_mode),
    }
}
pub(super) fn resume(
    services: &dyn CtlServices,
    raw: &str,
    text: Option<&str>,
    json_mode: bool,
) -> Outcome {
    let root = match services.resolve_state_root() {
        Ok(root) => root,
        Err(_) => {
            return error(
                "",
                ControlFailure::InvalidParams("Invalid state root.".into()),
                true,
                json_mode,
            );
        }
    };
    match services.resume_task(&root, raw, text) {
        Err(failure) => error(root.as_str(), failure, true, json_mode),
        Ok(()) => error(
            root.as_str(),
            ControlFailure::InvalidParams("Resume is unavailable in this checkpoint.".into()),
            true,
            json_mode,
        ),
    }
}
