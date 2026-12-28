//! Qualification of persisted workflow run authority.
mod check;
mod history;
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
mod witnesses;

pub use reason::{RuleFailure, RunReason};
