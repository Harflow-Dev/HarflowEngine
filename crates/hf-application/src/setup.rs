//! `harflow-setup`: the port it needs, the read-only status use case and the install and
//! uninstall use cases over it.
pub mod install;
pub mod port;
pub mod status;

mod antigravity;
mod claude_code;
mod cli_run;
mod codex;
mod context;
mod cursor;
mod desktop;
mod json_file;
mod opencode;
mod vibe;

#[cfg(test)]
#[path = "setup/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "setup/tests_cli.rs"]
mod tests_cli;

#[cfg(test)]
#[path = "setup/tests_install.rs"]
mod tests_install;

#[cfg(test)]
#[path = "setup/tests_install_cursor.rs"]
mod tests_install_cursor;

#[cfg(test)]
#[path = "setup/tests_uninstall.rs"]
mod tests_uninstall;
