//! Pure bootstrap values. No runtime or wire compatibility is implied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    Unsupported,
}

pub mod task_read;

pub mod event_read;

pub mod process;

pub mod environment;

pub mod ownership;

pub mod fixture;

pub mod task_watch;

pub mod capture;

pub mod recovery;

pub mod owner_runtime;

pub mod owner_policy;

pub mod backend_measurement;

pub mod backend;

pub mod prepared_launch;

pub mod claude_qualification;

pub mod conversation;

pub mod ctl;

pub mod timestamp;

pub mod workflow;

pub mod task_lifecycle;

pub mod task_launch;

pub mod task_runtime;

pub mod setup;
pub mod survivor;

pub mod mcp_allowlist;

pub mod py_int;

pub mod text;
mod text_word;

pub mod launch_options;

pub mod backend_capabilities;

pub mod launch_refusal;

pub mod stream_accumulator;

pub mod stream_observation;

pub mod stream_usage;

pub mod usage_limit;

pub mod resource_ledger;

pub mod workflow_run;
