//! Same-release task composition, independent of the diagnostic fixture runtime.
mod binding;
mod idle_admission;
mod launch_backend;
#[cfg(test)]
use idle_admission::fixture_idle_configuration_digest;
mod bootstrap;
mod owner_entry;
mod transfer;
mod writer;
mod writer_cause;
mod writer_entry;
mod writer_link;
pub use binding::{
    configuration_digest, invocation_arguments, invocation_digest, invocation_digest_for, timestamp,
};
mod environment;
mod io;
mod owner_stop;
mod stream;
mod stream_background;
#[cfg(test)]
mod stream_background_tests;
mod stream_blank_eof;
mod stream_eof_result;
#[cfg(test)]
mod stream_eof_result_tests;
mod stream_record;
mod stream_settlement;
mod stream_stop;
#[cfg(test)]
mod stream_tests;
mod task_projection;
mod writer_eof_result;
mod writer_stop;
pub use environment::EnvironmentSender;
mod idle_maintenance;
mod not_started;
mod owner_idle;
mod stderr_diagnostic;
pub mod store_options;
mod terminal_diagnostic;
mod terminal_turn_cap;
mod writer_finish;
mod writer_idle;
mod writer_runtime;
mod writer_service;
mod writer_terminal;
pub use writer_runtime::run_writer;
mod artifact_register;
mod artifact_register_write;
mod dispatch;
mod dispatch_child;
mod dispatch_failure;
mod dispatch_marked;
mod dispatch_open;
mod root_open;
mod workflow_mutation;
pub use artifact_register::register_artifact;
pub use workflow_mutation::{Authorized, authorize as authorize_workflow_mutation};
mod dispatch_policy;
mod dispatch_request;
pub use dispatch::run_for_ctl_exit;
mod caller_evidence;
mod control;
mod control_authority;
mod control_store;
mod control_survivors;
pub use control::{ReadsFactory, cancel_task, cancel_task_with, resume_task};
mod owner_cancel;
mod owner_exchange;
mod owner_loop;
mod owner_retain;
mod owner_runtime;
mod owner_spawn;
mod owner_start;
mod owner_survivors;
#[cfg(test)]
mod seams;
#[cfg(test)]
mod tests;
mod writer_slot;
#[cfg(test)]
use bootstrap::prepare_fixture_idle;
pub use bootstrap::{HeldRoot, prepare};
pub use owner_entry::OwnerEntry;
pub use owner_runtime::run_owner;
pub use transfer::{IntentReceiver, IntentSender};
pub use writer::Writer;
pub use writer_entry::WriterEntry;
pub use writer_link::{StderrDrain, WriterDrain, WriterLink};

/// A failed or late mutation is never replayed by the host.
#[derive(Debug)]
pub enum Error {
    Refused,
    /// The caller environment exceeds the launch bounds; produced only at admission.
    EnvironmentBounds,
    NotStarted(String),
    Poisoned,
    Storage(hf_storage::Error),
    Io(std::io::Error),
}
impl From<hf_storage::Error> for Error {
    fn from(error: hf_storage::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

mod agent_stream;
mod codex_stream;
mod event_retention;
mod writer_session;
