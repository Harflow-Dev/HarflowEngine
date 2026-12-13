//! Arguments of `mcp-allowlist`: `--backend` (required, one of six), `--json`, and an optional
//! `--allow` or `--remove` (not both). Errors follow argparse's order: option errors left to
//! right while tokens are consumed, then the missing `--backend`, then unrecognized tokens.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Opt, Scan, error, py_repr},
};
use hf_domain::mcp_allowlist::backend::{BACKENDS, Backend};

pub(super) const OPTIONS: [Opt; 3] = [
    Opt {
        flag: "--backend",
        value: true,
    },
    Opt {
        flag: "--allow",
        value: true,
    },
    Opt {
        flag: "--remove",
        value: true,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditArgs {
    pub remove: bool,
    pub entry: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpAllowlistArgs {
    pub json: bool,
    pub backend: Backend,
    pub edit: Option<EditArgs>,
}

fn invalid_choice(program: &str, value: &str) -> UsageError {
    let choices: Vec<String> = BACKENDS
        .iter()
        .map(|backend| format!("'{}'", backend.name()))
        .collect();
    error(
        program,
        format!(
            "argument --backend: invalid choice: {} (choose from {})",
            py_repr(value),
            choices.join(", ")
        ),
    )
}

/// The backend and the edit chosen so far, with the flag that chose the edit.
type Chosen<'a> = (Option<Backend>, Option<(&'a str, EditArgs)>);

/// The options in the order given: an invalid backend or a conflict stops at its own token.
fn consume<'a>(program: &str, parsed: &'a Scan) -> Result<Chosen<'a>, UsageError> {
    let mut backend = None;
    let mut edit: Option<(&str, EditArgs)> = None;
    for (flag, value) in parsed.values() {
        if *flag == "--backend" {
            backend = Some(Backend::parse(value).ok_or_else(|| invalid_choice(program, value))?);
            continue;
        }
        if let Some((earlier, _)) = &edit
            && earlier != flag
        {
            let message = format!("argument {flag}: not allowed with argument {earlier}");
            return Err(error(program, message));
        }
        let args = EditArgs {
            remove: *flag == "--remove",
            entry: value.clone(),
        };
        edit = Some((flag, args));
    }
    Ok((backend, edit))
}

/// `-h` ends the scan, but an earlier bad option is still an error.
pub(super) fn before_help(program: &str, parsed: &Scan) -> Result<(), UsageError> {
    consume(program, parsed).map(|_| ())
}

pub(super) fn parse(program: &str, parsed: &Scan) -> Result<Parsed, UsageError> {
    let (backend, edit) = consume(program, parsed)?;
    let backend = backend.ok_or_else(|| {
        error(
            program,
            "the following arguments are required: --backend".to_string(),
        )
    })?;
    Ok(Parsed::McpAllowlist(McpAllowlistArgs {
        json: parsed.json,
        backend,
        edit: edit.map(|(_, args)| args),
    }))
}

pub(super) fn help() -> String {
    concat!(
        "usage: harflow-ctl mcp-allowlist [-h] --backend\n",
        "                                 {claude,codex,opencode,vibe,antigravity,cursor}\n",
        "                                 [--json] [--allow ALLOW | --remove REMOVE]\n",
        "\n",
        "options:\n",
        "  -h, --help            show this help message and exit\n",
        "  --backend {claude,codex,opencode,vibe,antigravity,cursor}\n",
        "  --json\n",
        "  --allow ALLOW\n",
        "  --remove REMOVE\n",
    )
    .to_string()
}
