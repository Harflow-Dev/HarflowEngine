//! Exact, duplicate-refusing syntax for the initial execution subset.
use super::cli::{Parsed, UsageError};
use hf_application::ctl::task_run::RunRequest;
use std::collections::BTreeMap;
fn error(message: &str) -> UsageError {
    UsageError {
        program: "harflow-ctl".into(),
        message: message.into(),
    }
}
pub(super) fn parse(argv: &[String], enabled: bool) -> Option<Result<Parsed, UsageError>> {
    let command = argv.first()?.as_str();
    if (!enabled && matches!(command, "run" | "resume"))
        || !matches!(command, "run" | "cancel" | "resume")
    {
        return None;
    }
    Some(parse_command(command, &argv[1..]))
}
fn parse_command(command: &str, args: &[String]) -> Result<Parsed, UsageError> {
    let mut values = BTreeMap::new();
    let mut json = false;
    let mut task = None;
    let mut text = None;
    let mut positional = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        index += 1;
        if !positional && arg == "--" {
            positional = true;
            continue;
        }
        if !positional && matches!(arg.as_str(), "--help" | "-h") {
            return Ok(Parsed::Help(Some(match command {
                "run" => "run",
                "cancel" => "cancel",
                _ => "resume",
            })));
        }
        if !positional && arg == "--json" {
            if json {
                return Err(error("duplicate --json"));
            }
            json = true;
            continue;
        }
        if command != "run" && (positional || !arg.starts_with('-')) {
            if task.is_none() {
                task = Some(arg.clone());
                continue;
            }
            if command == "resume" && text.is_none() {
                text = Some(arg.clone());
                continue;
            }
            return Err(error("unrecognized or unsupported argument"));
        }
        if positional {
            return Err(error("unrecognized or unsupported argument"));
        }
        let (name, explicit) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(a, b)| (a, Some(b)));
        if command != "run"
            || !matches!(
                name,
                "--backend"
                    | "--freedom"
                    | "--repo"
                    | "--prompt"
                    | "--background-requirement"
                    | "--model"
                    | "--max-turns"
                    | "--reasoning-effort"
                    | "--network"
            )
        {
            return Err(error("unrecognized or unsupported argument"));
        }
        if values.contains_key(name) {
            return Err(error("duplicate run option"));
        }
        let value = match explicit {
            Some(value) => value.to_owned(),
            None => {
                let value = args
                    .get(index)
                    .ok_or_else(|| error("run option requires a value"))?;
                if value.starts_with("--") {
                    return Err(error("run option requires a value"));
                }
                index += 1;
                value.clone()
            }
        };
        values.insert(name.to_owned(), value);
    }
    finish(command, values, json, task, text)
}
fn finish(
    command: &str,
    mut values: BTreeMap<String, String>,
    json: bool,
    task: Option<String>,
    text: Option<String>,
) -> Result<Parsed, UsageError> {
    if command == "cancel" {
        return Ok(Parsed::Cancel {
            json,
            task_id: task.ok_or_else(|| error("task_id is required"))?,
        });
    }
    if command == "resume" {
        return Ok(Parsed::Resume {
            json,
            task_id: task.ok_or_else(|| error("task_id is required"))?,
            text,
        });
    }
    let background_requirement = match values.remove("--background-requirement").as_deref() {
        None | Some("required") => hf_domain::task_runtime::BackgroundRequirement::Required,
        Some("incidental") => hf_domain::task_runtime::BackgroundRequirement::Incidental,
        _ => {
            return Err(error(
                "--background-requirement must be required or incidental",
            ));
        }
    };
    let max_turns = values
        .remove("--max-turns")
        .map(|text| super::cli_scan::int_option_exact("harflow-ctl run", "--max-turns", &text))
        .transpose()?;
    let network = match values.remove("--network").as_deref() {
        None => None,
        Some("true") => Some(true),
        Some("false") => Some(false),
        Some(other) => {
            return Err(UsageError {
                program: "harflow-ctl run".into(),
                message: format!(
                    "argument --network: invalid choice: {} (choose from 'true', 'false')",
                    super::cli_scan::py_repr(other)
                ),
            });
        }
    };
    let (freedom, model, reasoning_effort) = (
        values.remove("--freedom"),
        values.remove("--model"),
        values.remove("--reasoning-effort"),
    );
    let mut required = |name| {
        values
            .remove(name)
            .ok_or_else(|| error("--backend, --repo and --prompt are required"))
    };
    Ok(Parsed::Run {
        json,
        request: RunRequest {
            backend: required("--backend")?,
            freedom,
            repo: required("--repo")?,
            prompt: required("--prompt")?,
            background_requirement,
            max_turns,
            model,
            reasoning_effort,
            network,
        },
    })
}
