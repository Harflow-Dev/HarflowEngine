//! The `harflow-setup` command flow, in the order Python checks things: parse, state root,
//! the dry-run conflict, client selection, the desktop-config check, then the action.
use super::{
    args::{Options, Parsed, parse},
    cli_mutate::{run_install, run_uninstall},
    help::HELP,
    render,
};
use hf_application::setup::{
    install::{NOT_YET, mutation_gate, serves},
    port::{EnvValue, SetupPort},
    status::status,
};
use hf_domain::setup::{
    client::{ClientId, config_path_without_desktop, desktop_config_text, parse_selection},
    inspection::status_exit_code,
    state_root::{self, check_override},
};

const PROGRAM: &str = "harflow-setup";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

fn usage(json: bool, message: &str) -> Outcome {
    Outcome {
        stdout: if json {
            render::usage_document(message)
        } else {
            String::new()
        },
        stderr: format!("{PROGRAM}: error: {message}\n"),
        code: 2,
    }
}

pub(super) fn setup_error(json: bool, message: &str) -> Outcome {
    Outcome {
        stdout: if json {
            render::setup_error_document(message)
        } else {
            String::new()
        },
        stderr: format!("error: {message}\n"),
        code: 1,
    }
}

/// The state-root override is checked, never read or created; a missing home is a setup error.
fn check_state_root(port: &dyn SetupPort, json: bool) -> Result<(), Outcome> {
    match port.env(state_root::ENV) {
        EnvValue::Utf8(value) => check_override(&value).map_err(|message| usage(json, message)),
        EnvValue::Other => Err(usage(json, state_root::INVALID)),
        EnvValue::Unset => match port.env("HOME") {
            EnvValue::Utf8(_) => Ok(()),
            EnvValue::Unset => Err(setup_error(json, "Could not determine home directory.")),
            EnvValue::Other => Err(setup_error(json, "HOME is not valid UTF-8")),
        },
    }
}

fn run_status(port: &dyn SetupPort, options: &Options, selected: &[ClientId]) -> Outcome {
    let desktop = options.desktop_config.as_deref().map(desktop_config_text);
    match status(port, selected, desktop.as_deref()) {
        Err(message) => setup_error(options.json, &message),
        Ok(report) => Outcome {
            stdout: if options.json {
                render::status_document(&report)
            } else {
                render::status_human(&report)
            },
            stderr: String::new(),
            code: status_exit_code(&report.inspections),
        },
    }
}

fn run_options(port: &dyn SetupPort, options: &Options) -> Outcome {
    let json = options.json;
    if let Err(outcome) = check_state_root(port, json) {
        return outcome;
    }
    if options.dry_run && (options.status || options.uninstall) {
        return usage(
            json,
            "--dry-run only applies to install, not to --status or --uninstall",
        );
    }
    let selected = match parse_selection(&options.client) {
        Ok(selected) => selected,
        Err(message) => return setup_error(json, &message),
    };
    if options.desktop_config.is_some() && !selected.contains(&ClientId::ClaudeDesktop) {
        return setup_error(json, &config_path_without_desktop());
    }
    if options.status {
        return run_status(port, options, &selected);
    }
    // A selection that includes a client that is not served is refused before the gate and before
    // any effect. Every client is served now, so this cannot fire; P28c3 removes it.
    if !selected.iter().all(|client| serves(*client)) {
        return setup_error(json, NOT_YET);
    }
    if !options.dry_run
        && let Some(message) = mutation_gate(port)
    {
        return setup_error(json, &message);
    }
    let desktop = options.desktop_config.as_deref().map(desktop_config_text);
    if options.uninstall {
        run_uninstall(port, options, &selected, desktop.as_deref())
    } else {
        run_install(port, options, &selected, desktop.as_deref())
    }
}

/// `run` for raw arguments: one that is not UTF-8 is a usage error naming its position.
pub fn run_os(argv: &[std::ffi::OsString], port: &dyn SetupPort) -> Outcome {
    let text: Vec<Option<&str>> = argv.iter().map(|arg| arg.to_str()).collect();
    let json = text.iter().flatten().any(|arg| *arg == "--json");
    match text.iter().position(Option::is_none) {
        Some(index) => usage(json, &format!("argument {} is not valid UTF-8", index + 1)),
        None => run(
            &text
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            port,
        ),
    }
}

/// Runs one invocation. `argv` excludes the program name.
pub fn run(argv: &[String], port: &dyn SetupPort) -> Outcome {
    let json = argv.iter().any(|arg| arg == "--json");
    match parse(argv) {
        Parsed::Help => Outcome {
            stdout: HELP.to_owned(),
            stderr: String::new(),
            code: 0,
        },
        Parsed::Usage(message) => usage(json, &message),
        Parsed::Run(options) => run_options(port, &options),
    }
}
