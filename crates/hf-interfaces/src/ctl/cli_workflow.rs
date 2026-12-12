//! Parsing and usage text of the workflow definition commands.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Opt, Scan, error, int_option_exact},
};
use hf_domain::ctl::py_int::PyInt;

/// The workflow commands that read or validate; they exist where the store reads do.
pub const READ_COMMANDS: [&str; 3] = ["workflow-validate", "workflow-list", "workflow-get"];
/// The workflow commands that change the catalog; they parse everywhere and the host
/// refuses them where it cannot write.
pub const WRITE_COMMANDS: [&str; 2] = ["workflow-save", "workflow-delete"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkflowArgs {
    Validate {
        json: bool,
        definition: String,
    },
    List {
        json: bool,
    },
    Get {
        json: bool,
        name: String,
    },
    Save {
        json: bool,
        name: String,
        definition: String,
        expected_revision: Option<PyInt>,
        expected_workflow_id: Option<String>,
    },
    Delete {
        json: bool,
        name: String,
    },
}

const DEFINITION: Opt = Opt {
    flag: "--definition",
    value: true,
};
const MONITOR_VIEW: Opt = Opt {
    flag: "--monitor-view",
    value: false,
};
const EXPECTED_REVISION: Opt = Opt {
    flag: "--expected-revision",
    value: true,
};
const EXPECTED_WORKFLOW_ID: Opt = Opt {
    flag: "--expected-workflow-id",
    value: true,
};

pub(super) fn is_workflow(name: &str) -> bool {
    READ_COMMANDS.contains(&name) || WRITE_COMMANDS.contains(&name)
}

pub(super) fn options(name: &str) -> Vec<Opt> {
    match name {
        "workflow-validate" => vec![DEFINITION],
        "workflow-list" => vec![MONITOR_VIEW],
        "workflow-save" => vec![DEFINITION, EXPECTED_REVISION, EXPECTED_WORKFLOW_ID],
        _ => Vec::new(),
    }
}

fn required(program: &str, missing: &[&str]) -> UsageError {
    error(
        program,
        format!(
            "the following arguments are required: {}",
            missing.join(", ")
        ),
    )
}

/// The value and the number of bare tokens it consumed.
pub(super) fn build(
    name: &str,
    program: &str,
    parsed: &Scan,
) -> Result<(Parsed, usize), UsageError> {
    let json = parsed.json;
    let positional = parsed.positionals.first().cloned();
    let definition = parsed.value("--definition").map(str::to_string);
    let wants_name = matches!(name, "workflow-get" | "workflow-save" | "workflow-delete");
    let wants_definition = matches!(name, "workflow-validate" | "workflow-save");
    let mut missing = Vec::new();
    if wants_name && positional.is_none() {
        missing.push("name");
    }
    if wants_definition && definition.is_none() {
        missing.push("--definition");
    }
    if !missing.is_empty() {
        return Err(required(program, &missing));
    }
    let name_value = positional.unwrap_or_default();
    let definition = definition.unwrap_or_default();
    let (args, used) = match name {
        "workflow-validate" => (WorkflowArgs::Validate { json, definition }, 0),
        "workflow-list" => (WorkflowArgs::List { json }, 0),
        "workflow-get" => (
            WorkflowArgs::Get {
                json,
                name: name_value,
            },
            1,
        ),
        "workflow-delete" => (
            WorkflowArgs::Delete {
                json,
                name: name_value,
            },
            1,
        ),
        _ => {
            let expected_revision = parsed
                .value("--expected-revision")
                .map(|raw| int_option_exact(program, "--expected-revision", raw))
                .transpose()?;
            let args = WorkflowArgs::Save {
                json,
                name: name_value,
                definition,
                expected_revision,
                expected_workflow_id: parsed.value("--expected-workflow-id").map(str::to_string),
            };
            (args, 1)
        }
    };
    Ok((Parsed::Workflow(args), used))
}

pub(super) fn help(name: &str) -> Option<String> {
    super::cli_workflow_help::text(name).map(str::to_string)
}
