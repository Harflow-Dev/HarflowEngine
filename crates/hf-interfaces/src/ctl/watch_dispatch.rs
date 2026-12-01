//! One bounded task-list wait with setup and gate deadlines from the same start.
use super::{
    cli::WatchArgs,
    dispatch::{CtlServices, Outcome, invalid_choice},
    read_dispatch::failure,
    read_errors::{ReadPath, describe},
    render,
};
use hf_application::ctl::task_reads::task_list_watch;
use hf_domain::{
    ctl::{identity::CTL_FORMAT, state_root::StateRoot},
    task_watch::{WatchRequest, WatchResult},
};
use serde_json::json;
use std::time::{Duration, Instant};

pub(super) fn run(
    root: &StateRoot,
    args: &WatchArgs,
    services: &dyn CtlServices,
    json_requested: bool,
) -> Outcome {
    let start = Instant::now();
    let wait = if args.cursor.is_some() {
        args.wait_seconds
    } else {
        0
    };
    // Parsing has already checked the range; retain a bounded conversion at this seam.
    let wait = u64::try_from(wait).unwrap_or(0).min(30);
    let operation = start + Duration::from_secs(wait + 2);
    let Some(mut reads) = services.reads() else {
        return invalid_choice("task-list-watch", json_requested);
    };
    reads.deadline = reads
        .deadline
        .min(start + Duration::from_secs(2))
        .min(operation);
    let Some(opener) = services.task_watch(root) else {
        return invalid_choice("task-list-watch", json_requested);
    };
    let request = WatchRequest {
        cursor: args.cursor.clone(),
        wait_seconds: u32::try_from(args.wait_seconds).unwrap_or(0),
    };
    match task_list_watch(&reads, root, &request, operation, &*opener) {
        Ok(result) => answer(&result),
        Err(error) => failure(true, &describe(&error, ReadPath::Watch, root.as_str())),
    }
}
fn encoded(result: &WatchResult) -> Option<String> {
    let payload = crate::watch_consumer::result_payload(result).ok()?;
    let line = render::line(&render::stamp(CTL_FORMAT, json!({"result": payload})));
    (line.len() <= 16384).then_some(line)
}
fn answer(result: &WatchResult) -> Outcome {
    // The fixed fallback contains no unbounded fields and is always a valid result.
    let stdout = encoded(result).unwrap_or_else(|| {
        render::line(&render::stamp(
            CTL_FORMAT,
            json!({"result": {"state": "unavailable", "cursor": null,
            "reason": "observation_unavailable"}}),
        ))
    });
    Outcome {
        stdout,
        ..Outcome::default()
    }
}
