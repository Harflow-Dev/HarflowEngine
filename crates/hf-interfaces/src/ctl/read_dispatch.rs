//! Runs the store-backed read commands and renders their outcomes.
use super::{
    cli::{PageArgs, Parsed},
    cursor,
    dispatch::{CtlServices, Outcome, invalid_choice},
    feed_dispatch, history_dispatch, pending_dispatch,
    py_exact::Exacts,
    py_float, read_docs,
    read_errors::{ErrorDoc, ReadPath, describe, inconsistent},
    render,
    task_docs::Inconsistent,
};
use hf_application::ctl::task_reads::{self as reads, CursorArg, PageMode, PageRequest, ReadError};
use hf_domain::{
    ctl::{caller::TERMINAL_STATUSES, identity::CTL_FORMAT, state_root::StateRoot},
    survivor::ReportingBinding,
};
use serde_json::{Value, json};

pub(super) fn failure(json: bool, doc: &ErrorDoc) -> Outcome {
    let stdout = if json {
        render::line(&render::stamp(CTL_FORMAT, json!({"error": doc.object()})))
    } else {
        String::new()
    };
    Outcome {
        stdout,
        stderr: format!("harflow-ctl: error: {}\n", doc.message),
        code: 1,
    }
}

/// `body` is the envelope payload; `plain` is what a run without `--json` prints.
pub(super) fn success(json: bool, body: Value, plain: Value) -> Outcome {
    success_with(json, body, plain, Exacts::default())
}

/// As `success`; `exacts` are integers of the bare result, written as they are stored.
pub(super) fn success_with(json: bool, body: Value, plain: Value, exacts: Exacts) -> Outcome {
    let stdout = if json {
        py_float::line_with(&render::stamp(CTL_FORMAT, body), &exacts.under("/result"))
    } else {
        py_float::pretty_with(&plain, &exacts)
    };
    Outcome {
        stdout,
        ..Outcome::default()
    }
}

pub(super) fn rendered<T>(
    json: bool,
    root: &StateRoot,
    outcome: Result<T, ReadError>,
    path: ReadPath,
    build: impl FnOnce(T) -> Result<(Value, Value), Inconsistent>,
) -> Outcome {
    rendered_with(json, root, outcome, path, |value| {
        build(value).map(|(body, plain)| (body, plain, Exacts::default()))
    })
}

/// As `rendered`, for a build that also returns the exact integers of the bare result.
pub(super) fn rendered_with<T>(
    json: bool,
    root: &StateRoot,
    outcome: Result<T, ReadError>,
    path: ReadPath,
    build: impl FnOnce(T) -> Result<(Value, Value, Exacts), Inconsistent>,
) -> Outcome {
    match outcome {
        Err(error) => failure(json, &describe(&error, path, root.as_str())),
        Ok(value) => match build(value) {
            Ok((body, plain, exacts)) => success_with(json, body, plain, exacts),
            Err(Inconsistent) => failure(json, &inconsistent(root.as_str())),
        },
    }
}

fn page_request(args: &PageArgs) -> PageRequest {
    let mode = match (&args.task_ids, &args.predecessor) {
        (_, Some(raw)) => PageMode::Successors(raw.clone()),
        (Some(raw), None) => PageMode::TaskIds(raw.split(',').map(str::to_string).collect()),
        (None, None) => PageMode::Plain,
    };
    let cursor = match &args.cursor {
        None => CursorArg::Absent,
        Some(raw) => cursor::decode(raw).map_or(CursorArg::Malformed, CursorArg::Valid),
    };
    PageRequest {
        mode,
        limit: args.limit,
        cursor,
        active_only: args.active_only,
        session: args.session_id.clone(),
    }
}

fn with_survivors(
    mut task: Value,
    json: bool,
    binding: Option<ReportingBinding>,
    terminal: bool,
    services: &dyn CtlServices,
    deadline: std::time::Instant,
) -> Value {
    if json
        && let (Some(binding), Some(object)) = (binding, task.as_object_mut())
        && let Some(report) = services.survivor_report(&binding, terminal, deadline)
    {
        object.insert("survivors".into(), report);
    }
    task
}

fn status(
    read: &reads::Reads<'_>,
    root: &StateRoot,
    services: &dyn CtlServices,
    task_id: &str,
    json: bool,
    observer_parent: bool,
    brief: bool,
) -> Outcome {
    let now = services.now_micros();
    let outcome = reads::status_with(read, root, task_id, brief);
    let parent = observer_parent.then(|| services.observer_parent());
    rendered(json, root, outcome, ReadPath::Managed, |out| {
        let task = read_docs::status_task(&out, now, &parent, brief)?;
        let terminal = TERMINAL_STATUSES.contains(&out.view.record.facts.status.as_str());
        let task = with_survivors(task, json, out.reporting, terminal, services, read.deadline);
        Ok((json!({"task": task.clone()}), task))
    })
}

/// `root` is the selected state root. The caller has already refused platforms without reads.
pub(super) fn run_read(
    parsed: &Parsed,
    root: &StateRoot,
    services: &dyn CtlServices,
    json_requested: bool,
) -> Outcome {
    if let Parsed::Watch(args) = parsed {
        return super::watch_dispatch::run(root, args, services, json_requested);
    }
    let Some(read) = services.reads() else {
        return invalid_choice(command_name(parsed), false);
    };
    let now = services.now_micros();
    match parsed {
        Parsed::List { json, since } => {
            let window = since.map(|secs| secs.saturating_mul(1_000_000));
            let since_us = match (window, now) {
                (None, _) => None,
                (Some(window), Some(now)) => Some(now.saturating_sub(window)),
                (Some(_), None) => {
                    let message = "the clock is unavailable; --since cannot be applied";
                    let doc = ErrorDoc {
                        code: "invalid_params",
                        message: message.to_string(),
                        data: None,
                    };
                    return failure(*json, &doc);
                }
            };
            let outcome = reads::list(&read, root, since_us);
            rendered(*json, root, outcome, ReadPath::Managed, |views| {
                let body = read_docs::list_body(&views, now)?;
                Ok((body.clone(), body))
            })
        }
        Parsed::Status {
            json,
            task_id,
            observer_parent,
            brief,
        } => status(
            &read,
            root,
            services,
            task_id,
            *json,
            *observer_parent,
            *brief,
        ),
        Parsed::StatusBatch {
            json,
            task_ids,
            observer_parent,
        } => {
            let ids: Vec<String> = task_ids.split(',').map(str::to_string).collect();
            let outcome = reads::status_batch(&read, root, &ids);
            let parent = observer_parent.then(|| services.observer_parent());
            rendered(*json, root, outcome, ReadPath::Managed, |out| {
                let body = read_docs::batch_body(&out, now, &parent, root.as_str())?;
                Ok((body.clone(), body))
            })
        }
        Parsed::Page(args) => {
            let path = if args.predecessor.is_some() {
                ReadPath::Successors
            } else {
                ReadPath::Page
            };
            let outcome = reads::page_with(&read, root, &page_request(args), &|view| {
                read_docs::item_size(view, now)
            });
            rendered(args.json, root, outcome, path, |page| {
                let result = read_docs::page_body(&page, now)?;
                Ok((json!({"result": result.clone()}), result))
            })
        }
        Parsed::Events(args) => history_dispatch::events(&read, root, args, now),
        Parsed::Prompt(args) => history_dispatch::prompt(&read, root, args),
        Parsed::Artifacts(args) => history_dispatch::artifacts(&read, root, args, services, now),
        Parsed::Recovery(args) => feed_dispatch::recovery(&read, root, args),
        Parsed::Interactions(args) => feed_dispatch::interactions(&read, root, args),
        Parsed::Statistics(args) => feed_dispatch::statistics(&read, root, args, services),
        Parsed::PendingPage(args) => pending_dispatch::page(&read, root, args, services),
        Parsed::PendingStatus(args) => pending_dispatch::status(&read, root, args, services),
        other => invalid_choice(command_name(other), false),
    }
}

fn command_name(parsed: &Parsed) -> &'static str {
    match parsed {
        Parsed::Backends => "backends",
        Parsed::Run { .. } => "run",
        Parsed::Cancel { .. } => "cancel",
        Parsed::Resume { .. } => "resume",
        Parsed::List { .. } => "list",
        Parsed::Status { .. } => "status",
        Parsed::StatusBatch { .. } => "status-batch",
        Parsed::Page(_) => "task-list-page",
        Parsed::Events(_) => "task-events",
        Parsed::Prompt(_) => "task-prompt",
        Parsed::Artifacts(_) => "task-artifacts",
        Parsed::Register(_) => "register-artifact",
        Parsed::Recovery(_) => "recovery-activity",
        Parsed::Interactions(_) => "interaction-events",
        Parsed::Statistics(_) => "statistics-page",
        Parsed::Watch(_) => "task-list-watch",
        Parsed::PendingPage(_) => "task-pending-page",
        Parsed::PendingStatus(_) => "task-pending-status",
        Parsed::StateInspect { .. } => "state-inspect",
        Parsed::StateRecover { .. } => "state-recover",
        Parsed::LaunchSettle { .. } => "launch-settle",
        Parsed::ResourcesRepair { .. } => "resources-repair",
        Parsed::ResourcesRelease { .. } => "resources-release",
        Parsed::Cleanup { scratch: true, .. } => "scratch clean",
        Parsed::Cleanup { scratch: false, .. } => "worktree-remove",
        Parsed::VersionInfo { .. } => "version-info",
        Parsed::Help(_) => "help",
        Parsed::Workflow(_) => "workflow",
        Parsed::McpAllowlist(_) => "mcp-allowlist",
    }
}
