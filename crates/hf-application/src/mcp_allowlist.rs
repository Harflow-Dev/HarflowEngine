//! `harflow-ctl mcp-allowlist`: reading a harness's global MCP approval rules, and the gates an
//! edit passes before it is refused until positive human verification exists.
pub mod edit;
pub mod port;
pub mod read;

#[cfg(test)]
#[path = "mcp_allowlist/tests.rs"]
mod tests;
