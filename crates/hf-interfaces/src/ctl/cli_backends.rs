//! Advisory PATH inventory: presence is not runtime readiness or permission evidence.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Scan, error},
};

/// Display evidence for one registered backend, independent of run capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendPresence {
    pub name: &'static str,
    pub installed: bool,
}

pub(super) fn parse(program: &str, scanned: &Scan) -> Result<Parsed, UsageError> {
    if scanned.json {
        return Err(error(
            program,
            "backends currently serves plain output only; --json is unavailable".into(),
        ));
    }
    Ok(Parsed::Backends)
}

pub(super) fn render(presence: &BackendPresence) -> String {
    let status = if presence.installed {
        "installed"
    } else {
        "not found on PATH"
    };
    format!("{}  {status}\n", presence.name)
}

pub(super) fn run(
    services: &dyn super::dispatch::CtlServices,
    json_requested: bool,
) -> super::dispatch::Outcome {
    match services.backend_inventory() {
        Some(presence) => super::dispatch::Outcome {
            stdout: render(&presence),
            ..Default::default()
        },
        None => super::dispatch::invalid_choice("backends", json_requested),
    }
}

pub(super) fn help() -> String {
    "usage: harflow-ctl backends [-h]\n\nReport whether the registered Claude executable is found on PATH without launching it.\nPlain output only; --json is unavailable.\n".into()
}
