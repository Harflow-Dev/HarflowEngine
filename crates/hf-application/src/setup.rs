//! Read-only `harflow-setup --status`: the port it needs and the use case over it.
pub mod port;
pub mod status;

mod antigravity;
mod claude_code;
mod codex;
mod context;
mod cursor;
mod desktop;
mod opencode;
mod vibe;

#[cfg(test)]
#[path = "setup/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "setup/tests_cli.rs"]
mod tests_cli;
