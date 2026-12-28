#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Reserved backends adapter seam; no runtime implementation.

pub mod antigravity;
pub mod claude_measurement;

pub mod claude_offline;

pub mod claude_qualification;

pub mod claude_live_probe;

pub mod backend_launch;

pub mod claude;

pub mod codex;
pub mod vibe;
