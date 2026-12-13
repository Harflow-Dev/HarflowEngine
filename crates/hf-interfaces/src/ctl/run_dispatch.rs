use super::{
    dispatch::{CtlServices, Outcome},
    read_dispatch,
    read_errors::{self, ErrorDoc, ReadPath},
    render,
};
use hf_application::backend_launch::check_launch_options;
use hf_application::ctl::{
    task_reads::ReadError,
    task_run::{RunFailure, RunRequest},
};
use hf_domain::{ctl::identity::CTL_FORMAT, launch_options::CapabilityRefusal, text::py_is_blank};
use serde_json::json;
const WARNING: &str =
    "harflow-ctl: experimental run/status checkpoint; launch acceptance is not completion.\n";
fn failure(message: &str, unknown: bool, json_mode: bool) -> Outcome {
    let doc = if unknown {
        json!({"unknown":{"message":message}})
    } else {
        json!({"error":{"code":"invalid_params","message":message}})
    };
    Outcome {
        stdout: if json_mode {
            render::line(&render::stamp(CTL_FORMAT, doc))
        } else {
            String::new()
        },
        stderr: if json_mode {
            String::new()
        } else {
            format!("harflow-ctl: error: {message}\n")
        },
        code: if unknown { 3 } else { 1 },
    }
}
/// The refusals decided before any state root is touched, in the order of ctl.py:1658-1666.
fn gate(services: &dyn CtlServices, request: &RunRequest) -> Result<(), String> {
    if py_is_blank(&request.prompt) {
        return Err(CapabilityRefusal::EmptyPrompt.message());
    }
    let capabilities = services
        .backend_capabilities(&request.backend)
        .filter(|_| request.backend == "claude")
        .ok_or("Only the claude backend can be started by this engine build.")?;
    check_launch_options(capabilities, &request.raw_options()).map_err(|e| e.message())?;
    if request.prompt.len() > 1_048_576 || request.prompt.contains('\0') {
        return Err("Prompt must be at most 1 MiB and contain no NUL character.".into());
    }
    // P-P05-8: a model the CLI could parse as an option or that cannot be stored is refused here.
    if request
        .model
        .as_deref()
        .is_some_and(|m| m.len() > 2048 || m.starts_with('-') || m.chars().any(char::is_control))
    {
        return Err(CapabilityRefusal::ModelInvalid.message());
    }
    Ok(())
}
pub(super) fn run(services: &dyn CtlServices, request: &RunRequest, json_mode: bool) -> Outcome {
    if let Err(message) = gate(services, request) {
        return failure(&message, false, json_mode);
    }
    let root = match services.resolve_state_root() {
        Ok(root) => root,
        Err(_) => return failure("Invalid state root.", false, json_mode),
    };
    match services.run_task(&root, request) {
        Ok(task_id) => Outcome {
            stdout: if json_mode {
                render::line(&render::stamp(
                    CTL_FORMAT,
                    json!({"result":{"task_id":task_id}}),
                ))
            } else {
                format!("{task_id}\n")
            },
            stderr: WARNING.into(),
            code: 0,
        },
        Err(RunFailure::Refused(message)) => failure(&message, false, json_mode),
        Err(RunFailure::Unknown(message)) => failure(&message, true, json_mode),
        // Definite refusals before T0: the same documents the reads give for the same root.
        Err(RunFailure::State(inspection)) => {
            let root = inspection.state_root.clone();
            let doc =
                read_errors::describe(&ReadError::State(inspection), ReadPath::Managed, &root);
            read_dispatch::failure(json_mode, &doc)
        }
        Err(RunFailure::Busy(message)) => {
            read_dispatch::failure(json_mode, &ErrorDoc::new("state_busy", message))
        }
    }
}
