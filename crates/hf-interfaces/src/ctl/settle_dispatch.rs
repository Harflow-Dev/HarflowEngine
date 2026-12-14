//! Refuse settlement after the bounded caller observation; no task is resolved.
use super::{
    dispatch::{CtlServices, Outcome},
    render,
};
use hf_application::ctl::task_reads::{PendingFailure, ReadError, settlement_caller_gate};
use hf_domain::ctl::{
    caller::{GatePath, RefusalKind, marker_refusal},
    identity::CTL_FORMAT,
};
use serde_json::json;

const MARKER: &str = "HARFLOW_TASK_ID, PB_TASK_ID or a worker depth is set; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";

fn refusal(code: &str, message: &str, json_mode: bool) -> Outcome {
    Outcome {
        stdout: if json_mode {
            render::line(&render::stamp(
                CTL_FORMAT,
                json!({"error": {"code": code, "message": message}}),
            ))
        } else {
            String::new()
        },
        stderr: format!("harflow-ctl: error: {message}\n"),
        code: 1,
    }
}

pub(super) fn run(
    services: &dyn CtlServices,
    json: bool,
    verb: &str,
    unavailable: &str,
) -> Outcome {
    let prefix = format!("Only a verified human may {verb}: ");
    if marker_refusal(GatePath::DirectOnly, services.caller_markers()).is_some() {
        return refusal("agent_caller", &format!("{prefix}{MARKER}"), json);
    }
    let result = services.resolve_state_root().ok().and_then(|root| {
        services
            .reads()
            .map(|reads| settlement_caller_gate(&reads, &root, &services.pending_limits()))
    });
    match result {
        Some(Ok(())) => refusal("invalid_params", unavailable, json),
        Some(Err(
            ReadError::Refused(RefusalKind::Agent)
            | ReadError::Pending(PendingFailure::Check {
                code: "agent_caller",
                ..
            }),
        )) => refusal(
            "agent_caller",
            &format!("{prefix}an agent caller was detected"),
            json,
        ),
        _ => refusal(
            "caller_undecidable",
            &format!("{prefix}it could not be established that no agent is running this"),
            json,
        ),
    }
}
