//! Arguments of `register-artifact`: the path, `--kind` (required, a fixed choice) and
//! `--note`. Usage errors precede every authority decision.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Opt, Scan, error, py_repr},
};
use hf_application::ctl::artifact_register::{KINDS, RegisterRequest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterArgs {
    pub json: bool,
    pub request: RegisterRequest,
}

pub(super) const OPTIONS: [Opt; 2] = [
    Opt {
        flag: "--kind",
        value: true,
    },
    Opt {
        flag: "--note",
        value: true,
    },
];

pub(super) fn parse(program: &str, parsed: &Scan) -> Result<Parsed, UsageError> {
    let kind = parsed.value("--kind");
    if let Some(kind) = kind
        && !KINDS.contains(&kind)
    {
        let choices: Vec<String> = KINDS.iter().map(|name| py_repr(name)).collect();
        let message = format!(
            "argument --kind: invalid choice: {} (choose from {})",
            py_repr(kind),
            choices.join(", ")
        );
        return Err(error(program, message));
    }
    let path = parsed.positionals.first();
    let mut missing = Vec::new();
    if path.is_none() {
        missing.push("path");
    }
    if kind.is_none() {
        missing.push("--kind");
    }
    if !missing.is_empty() {
        let message = format!(
            "the following arguments are required: {}",
            missing.join(", ")
        );
        return Err(error(program, message));
    }
    Ok(Parsed::Register(RegisterArgs {
        json: parsed.json,
        request: RegisterRequest {
            path: path.cloned().unwrap_or_default(),
            kind: kind.unwrap_or_default().to_owned(),
            note: parsed.value("--note").unwrap_or_default().to_owned(),
        },
    }))
}

pub(super) const HELP: &str = concat!(
    "usage: harflow-ctl register-artifact [-h] --kind {screenshot,log,report,other}\n",
    "                                     [--note NOTE] [--json]\n",
    "                                     path\n",
    "\n",
    "Register an artifact reference. Retry catalog-preparation errors to advance\n",
    "bounded caller indexing.\n",
    "\n",
    "positional arguments:\n",
    "  path\n",
    "\n",
    "options:\n",
    "  -h, --help            show this help message and exit\n",
    "  --kind {screenshot,log,report,other}\n",
    "  --note NOTE\n",
    "  --json\n",
);
