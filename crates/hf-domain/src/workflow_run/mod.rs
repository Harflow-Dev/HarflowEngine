//! Persisted workflow run qualification and state rules.
mod check;
pub mod derive;
mod equality;
mod history;
pub mod initial;
mod irregular;
pub mod qualify;
mod reason;
mod shape_context;
mod shape_decision;
mod shape_dependency;
mod shape_dispatch;
mod shape_execution;
mod shape_message;
mod shape_result;
mod shape_root;
pub mod status;
pub mod update;
mod witnesses;

pub use reason::{RuleFailure, RunReason};

pub fn known_root_fields() -> impl Iterator<Item = &'static str> {
    [
        shape_root::CORE,
        shape_root::RUN_METADATA,
        shape_root::RUN_CONTEXT_AND_RECOVERY,
        shape_root::RUN_EVENTS_AND_RECEIPTS,
    ]
    .into_iter()
    .flatten()
    .map(|(name, _)| *name)
}
