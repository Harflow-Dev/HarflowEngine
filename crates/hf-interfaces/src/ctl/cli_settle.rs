//! Parsers for gated launch settlement and resource reservation release.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Opt, Scan, error},
};

pub(super) const OPTIONS: [Opt; 2] = [
    Opt {
        flag: "--task-id",
        value: true,
    },
    Opt {
        flag: "--confirm-uncertain",
        value: false,
    },
];

pub(super) fn parse(program: &str, parsed: &Scan) -> Result<Parsed, UsageError> {
    let mut missing = Vec::new();
    if parsed.value("--task-id").is_none() {
        missing.push("--task-id");
    }
    if !parsed.flag("--confirm-uncertain") {
        missing.push("--confirm-uncertain");
    }
    if !missing.is_empty() {
        return Err(error(
            program,
            format!(
                "the following arguments are required: {}",
                missing.join(", ")
            ),
        ));
    }
    Ok(Parsed::LaunchSettle {
        json: parsed.json,
        task_id: parsed.value("--task-id").unwrap_or_default().to_string(),
    })
}

pub(super) const RELEASE_OPTIONS: [Opt; 3] = [
    Opt {
        flag: "--reservation-id",
        value: true,
    },
    Opt {
        flag: "--confirm-uncertain",
        value: false,
    },
    Opt {
        flag: "--also-release-session",
        value: false,
    },
];

pub(super) fn release(program: &str, parsed: &Scan) -> Result<Parsed, UsageError> {
    let mut missing = Vec::new();
    if parsed.value("--reservation-id").is_none() {
        missing.push("--reservation-id");
    }
    if !parsed.flag("--confirm-uncertain") {
        missing.push("--confirm-uncertain");
    }
    if !missing.is_empty() {
        return Err(error(
            program,
            format!(
                "the following arguments are required: {}",
                missing.join(", ")
            ),
        ));
    }
    Ok(Parsed::ResourcesRelease { json: parsed.json })
}
