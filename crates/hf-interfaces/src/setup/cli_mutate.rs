//! The install, dry-run and uninstall actions of `harflow-setup`: the use case, then its output.
use super::{
    args::Options,
    cli::{Outcome, setup_error},
    render_action::{
        Expected, action_document, closing_text, install_header, install_warnings, report_human,
    },
};
use hf_application::setup::{
    install::{Request, install, uninstall},
    port::SetupPort,
    status::inspect_all,
};
use hf_domain::setup::{
    client::{ClientId, named_clients},
    outcome::{install_exit_code, uninstall_exit_code},
};

fn request<'a>(
    options: &Options,
    selected: &'a [ClientId],
    named: &'a [ClientId],
    desktop: Option<&'a str>,
) -> Request<'a> {
    Request {
        selected,
        named,
        desktop_config: desktop,
        dry_run: options.dry_run,
    }
}

/// Install, or `--dry-run`. A missing server is a setup error and nothing runs.
pub(super) fn run_install(
    port: &dyn SetupPort,
    options: &Options,
    selected: &[ClientId],
    desktop: Option<&str>,
) -> Outcome {
    let named = named_clients(&options.client);
    let ask = request(options, selected, &named, desktop);
    let report = match install(port, &ask) {
        Ok(report) => report,
        Err(message) => return setup_error(options.json, &message),
    };
    let stdout = if options.json {
        let inspections = inspect_all(port, selected, desktop);
        let expected = Expected {
            server_path: Some(&report.registration.command),
            path_env: Some(&report.registration.path_env),
        };
        action_document(&inspections, &report.results, &expected)
    } else {
        [
            install_header(&report),
            report_human(&report.results),
            closing_text(&report.results),
        ]
        .concat()
    };
    Outcome {
        stdout,
        stderr: install_warnings(&report),
        code: install_exit_code(&report.results),
    }
}

pub(super) fn run_uninstall(
    port: &dyn SetupPort,
    options: &Options,
    selected: &[ClientId],
    desktop: Option<&str>,
) -> Outcome {
    let named = named_clients(&options.client);
    let report = uninstall(port, &request(options, selected, &named, desktop));
    let stdout = if options.json {
        let inspections = inspect_all(port, selected, desktop);
        let expected = Expected {
            server_path: None,
            path_env: None,
        };
        action_document(&inspections, &report.results, &expected)
    } else {
        [report_human(&report.results), closing_text(&report.results)].concat()
    };
    Outcome {
        stdout,
        stderr: String::new(),
        code: uninstall_exit_code(&report.results),
    }
}
