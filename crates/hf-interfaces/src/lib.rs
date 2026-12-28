#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Diagnostic formatting only; no CLI or MCP production protocol.
pub mod antigravity_input;
pub mod antigravity_ndjson;
pub mod event_consumer;
pub mod task_consumer;

#[cfg(test)]
#[path = "fixture_tests.rs"]
mod fixture_tests;
use hf_domain::Readiness;
pub fn describe(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::Unsupported => "experimental scaffold; engine operations unsupported",
    }
}

pub mod fixture;

pub mod watch_codec;
pub mod watch_consumer;

pub mod owner_storage_codec;

pub mod owner_profile;

pub mod owner_preparation;

pub mod backend_measurement;

pub mod claude_stream;

pub mod claude_ndjson;

pub mod py_json;

pub mod stream_events;

pub mod prepared_launch;

pub mod claude_qualification;

pub mod claude_live_credential;

pub mod ctl;

pub mod fixture_port;

pub mod artifact_codec;

pub mod workflow;

pub mod task_lifecycle;

pub mod task_runtime;

pub mod setup;
pub mod survivor;

pub mod codex_config;
pub mod codex_ndjson;
mod created_at;
mod stream_diagnostics;
pub mod stream_drain;
mod stream_line;
pub mod vibe_ndjson;

pub mod workflow_run;
