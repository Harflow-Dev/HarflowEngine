//! `harflow-setup`: the port it needs, the read-only status use case and the install and
//! uninstall use cases over it.
pub mod install;
pub mod port;
pub mod status;

mod antigravity;
mod claude_code;
mod cli_flow;
mod cli_run;
mod codex;
mod context;
mod cursor;
mod desktop;
mod json_file;
mod opencode;
mod vibe;
mod vibe_flow;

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
#[path = "setup/tests_cli_install.rs"]
mod tests_cli_install;

#[cfg(test)]
#[path = "setup/tests_cli_uninstall.rs"]
mod tests_cli_uninstall;

#[cfg(test)]
#[path = "setup/tests_cli_rows.rs"]
mod tests_cli_rows;

#[cfg(test)]
#[path = "setup/tests_cli_removal.rs"]
mod tests_cli_removal;

#[cfg(test)]
#[path = "setup/tests_cli_faults.rs"]
mod tests_cli_faults;

#[cfg(test)]
#[path = "setup/tests_install_cursor.rs"]
mod tests_install_cursor;

#[cfg(test)]
#[path = "setup/tests_uninstall.rs"]
mod tests_uninstall;

#[cfg(test)]
#[path = "setup/tests_vibe_rows.rs"]
mod tests_vibe_rows;

#[cfg(test)]
#[path = "setup/tests_vibe_replace.rs"]
mod tests_vibe_replace;

#[cfg(test)]
#[path = "setup/tests_vibe_flow.rs"]
mod tests_vibe_flow;

#[cfg(test)]
#[path = "setup/tests_vibe_faults.rs"]
mod tests_vibe_faults;

#[cfg(test)]
#[path = "setup/tests_vibe_uninstall.rs"]
mod tests_vibe_uninstall;
