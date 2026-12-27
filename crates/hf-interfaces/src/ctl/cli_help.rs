//! Usage text for the implemented ctl commands.
use super::{cli_feeds, cli_pending};

pub(super) fn help_outcome(
    command: Option<&str>,
    services: &dyn super::dispatch::CtlServices,
) -> super::dispatch::Outcome {
    super::dispatch::Outcome {
        stdout: help_text_with_inventory(command, services.backend_inventory_supported()),
        ..Default::default()
    }
}

pub fn help_text(command: Option<&str>) -> String {
    help_text_with_inventory(command, false)
}

pub(super) fn help_text_with_inventory(command: Option<&str>, inventory: bool) -> String {
    if command == Some("backends") {
        return super::cli_backends::help();
    }
    if command == Some("task-list-watch") {
        return super::cli_watch::help();
    }
    if let Some(text) =
        command.and_then(|name| cli_feeds::help(name).or_else(|| cli_pending::help(name)))
    {
        return text;
    }
    if command == Some("mcp-allowlist") {
        return super::cli_mcp::help();
    }
    if let Some(text) = command.and_then(super::cli_workflow::help) {
        return text;
    }
    if let Some(text) = command.and_then(super::cli_cleanup::help) {
        return text.to_string();
    }
    match command {
        Some("run") => "usage: harflow-ctl run --backend claude [--freedom read_only|write_in_repo|publish|unrestricted] --repo ABS --prompt TEXT [--model MODEL] [--max-turns N] [--reasoning-effort low|medium|high|xhigh] [--network true|false] [--background-requirement required|incidental] [--json]\n".into(),
        Some("cancel") => "usage: harflow-ctl cancel TASK [--json]\n".into(),
        Some("resume") => "usage: harflow-ctl resume TASK [TEXT] [--json]\n".into(),
        Some("resources-repair") => resources_repair_help(),
        Some("resources-release") => resources_release_help(),
        Some("launch-settle") => "usage: harflow-ctl launch-settle [-h] --task-id TASK_ID --confirm-uncertain [--json]\n".to_string(),
        Some("state-recover") => "usage: harflow-ctl state-recover [-h] --operation-id OPERATION_ID\n                                 --confirmation-token CONFIRMATION_TOKEN [--json]\n".to_string(),
        Some("version-info") => "usage: harflow-ctl version-info [-h] [--json]\n".to_string(),
        Some("list") => "usage: harflow-ctl list [-h] [--since SINCE] [--json]\n".to_string(),
        Some("status") => concat!(
            "usage: harflow-ctl status [-h] [--json] [--observer-parent] [--brief]\n",
            "                          task_id\n"
        )
        .to_string(),
        Some("task-events") => concat!(
            "usage: harflow-ctl task-events [-h] [--from {newest,oldest} | --cursor CURSOR]\n",
            "                               [--limit LIMIT] [--kinds KINDS | --all-kinds]\n",
            "                               [--json]\n",
            "                               task_id\n"
        )
        .to_string(),
        Some("task-prompt") => concat!(
            "usage: harflow-ctl task-prompt [-h] [--max-bytes MAX_BYTES] [--json]\n",
            "                               task_id\n"
        )
        .to_string(),
        Some("register-artifact") => super::cli_register::HELP.to_string(),
        Some("task-artifacts") => concat!(
            "usage: harflow-ctl task-artifacts [-h] [--cursor CURSOR] [--limit LIMIT]\n",
            "                                  [--json]\n",
            "                                  task_id\n"
        )
        .to_string(),
        Some("status-batch") => concat!(
            "usage: harflow-ctl status-batch [-h] --task-ids TASK_IDS [--json]\n",
            "                                [--observer-parent]\n"
        )
        .to_string(),
        Some("task-list-page") => concat!(
            "usage: harflow-ctl task-list-page [-h] [--json] [--limit LIMIT] [--cursor CURSOR]\n",
            "                                  [--active-only] [--session-id SESSION_ID]\n",
            "                                  [--task-ids TASK_IDS]\n",
            "                                  [--predecessor-task-id PREDECESSOR_TASK_ID]\n"
        )
        .to_string(),
        Some(_) => "usage: harflow-ctl state-inspect [-h] [--json]\n".to_string(),
        None => root_help(inventory),
    }
}

fn root_help(inventory: bool) -> String {
    format!(
        concat!(
            "usage: harflow-ctl [-h] command ...\n\n",
            "commands:\n",
            "{}",
            "  version-info       report side-effect-free Harflow v1 compatibility\n",
            "  state-inspect      inspect state without mutation\n",
            "  workflow-validate  validate workflows\n",
            "  workflow-list      list workflows\n",
            "  workflow-get       get workflows\n",
            "  workflow-save      save workflows\n",
            "  workflow-delete    delete workflows\n",
            "  mcp-allowlist      inspect or explicitly edit harness-global MCP approval rules\n\n",
            "State root: HARFLOW_STATE_ROOT, otherwise the home directory's .harflow.\n",
        ),
        if inventory {
            "  backends           report registered Claude executable presence on PATH\n"
        } else {
            ""
        },
    )
}

fn resources_repair_help() -> String {
    concat!(
        "usage: harflow-ctl resources-repair [-h] [--json]\n\n",
        "Resource ledger repair is unavailable.\n\noptions:\n",
        "  -h, --help  show this help message and exit\n",
        "  --json\n"
    )
    .to_string()
}

fn resources_release_help() -> String {
    concat!(
        "usage: harflow-ctl resources-release [-h] --reservation-id RESERVATION_ID\n",
        "                                     --confirm-uncertain [--also-release-session] [--json]\n\n",
        "Resource reservation release is unavailable.\n\noptions:\n",
        "  -h, --help  show this help message and exit\n",
        "  --reservation-id RESERVATION_ID\n",
        "  --confirm-uncertain\n",
        "  --also-release-session\n",
        "  --json\n"
    )
    .to_string()
}
