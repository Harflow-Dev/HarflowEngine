//! Workflow definition text: the JSON reader and writers of the Python reference, and the
//! text of every validation refusal.
pub mod json_render;
pub mod json_text;
pub mod messages;
mod messages_candidate;
mod messages_graph;
/// The float formatter lives in `ctl`; this path keeps the value-table test pointing at it.
pub mod py_float {
    pub use crate::ctl::py_float::repr;
}
pub mod repr;

pub use messages_graph::reason_message;

pub mod messages_catalog;

pub mod messages_snapshot;
