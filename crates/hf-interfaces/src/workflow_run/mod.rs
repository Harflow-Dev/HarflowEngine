//! Text and output documents of workflow runs.
pub mod compact;
mod compact_budget;
mod compact_rows;
pub mod detail;
pub mod fields;
pub mod header;
pub mod history;
pub mod list_filters;
pub mod list_page;
mod output;
pub mod preview_text;
pub mod reason_text;
mod recovery;
mod resources;
pub mod run_cursor;
pub mod status;

/// A refused read, in the words of the reference engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputRefusal(pub String);
