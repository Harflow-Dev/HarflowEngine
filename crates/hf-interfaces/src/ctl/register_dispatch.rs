//! Runs `register-artifact` and writes its documents.
use super::{
    cli::RegisterArgs,
    dispatch::{CtlServices, Outcome},
    read_dispatch,
    read_errors::{self, ReadPath},
    register_render, render,
};
use hf_application::ctl::artifact_register::RegisterFailure;
use hf_domain::ctl::identity::CTL_FORMAT;
use serde_json::json;

fn refusal(code: &str, message: &str, json_mode: bool) -> Outcome {
    Outcome {
        stdout: if json_mode {
            register_render::error_line(code, message)
        } else {
            String::new()
        },
        stderr: format!("harflow-ctl: error: {message}\n"),
        code: 1,
    }
}

pub(super) fn run(services: &dyn CtlServices, args: &RegisterArgs) -> Outcome {
    let json_mode = args.json;
    match services.register_artifact(&args.request) {
        Ok(registered) => {
            let task = registered.task.as_str();
            Outcome {
                stdout: if json_mode {
                    register_render::success_line(task, &registered.item)
                } else {
                    register_render::plain(task, &registered.item)
                },
                stderr: String::new(),
                code: 0,
            }
        }
        Err(RegisterFailure::Undecidable(message)) => {
            refusal("caller_undecidable", &message, json_mode)
        }
        Err(RegisterFailure::Artifact(message)) => refusal("artifact_error", &message, json_mode),
        Err(RegisterFailure::Unknown(message)) => Outcome {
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
        },
        Err(RegisterFailure::Read(failure)) => {
            let root = services
                .resolve_state_root()
                .map(|root| root.as_str().to_owned())
                .unwrap_or_default();
            let doc = read_errors::describe(&failure, ReadPath::Managed, &root);
            read_dispatch::failure(json_mode, &doc)
        }
    }
}
