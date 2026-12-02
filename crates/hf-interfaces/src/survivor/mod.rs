//! Private attribution archive and reporting-only status projection.
mod archive;
mod chain;
mod project;

pub use archive::{
    ARCHIVE_LIMIT, Coverage, archive_matches, extend_archive, extend_archive_with,
    record_final_scan,
};
pub use project::{project, project_binding};

pub type Report = serde_json::Value;
