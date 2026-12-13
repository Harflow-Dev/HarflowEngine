#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! `harflow-setup`: registers or inspects the Harflow server in each client's configuration.
//! This engine serves `--status`, and install, `--dry-run` and `--uninstall` for the Claude desktop
//! app and Cursor; the other clients refuse until their slice lands.
#[cfg(unix)]
mod adapter;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::Write;
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let outcome = hf_interfaces::setup::cli::run_os(&argv, &adapter::HostSetup::default());
    // Output failures such as a closed pipe must not panic or change the exit code.
    let _ = std::io::stdout().write_all(outcome.stdout.as_bytes());
    let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());
    let _ = std::io::stdout().flush();
    std::process::ExitCode::from(u8::try_from(outcome.code).unwrap_or(1))
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("harflow-setup is not available on this platform");
    std::process::ExitCode::from(1)
}
