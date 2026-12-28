//! Normalized predicates for a bounded run-header walk.

use super::meta::RunMeta;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunScope {
    Root,
    Nested,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFilters {
    pub workflow_id: Option<String>,
    pub repo: Option<String>,
    pub status: Option<Vec<String>>,
    pub since: Option<f64>,
    pub before: Option<f64>,
    pub title_contains: Option<String>,
    pub scope: Option<RunScope>,
}

impl RunFilters {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

pub fn matches(filters: &RunFilters, meta: &RunMeta, status: &str, created_at: f64) -> bool {
    filters
        .workflow_id
        .as_ref()
        .is_none_or(|id| meta.workflow_id.as_ref() == Some(id))
        && filters
            .repo
            .as_ref()
            .is_none_or(|repo| meta.repo_path == *repo)
        && filters
            .status
            .as_ref()
            .is_none_or(|names| names.iter().any(|name| name == status))
        && filters.since.is_none_or(|since| created_at >= since)
        && filters.before.is_none_or(|before| created_at < before)
        && filters
            .title_contains
            .as_deref()
            .is_none_or(|needle| meta.name_folded.contains(needle))
        && filters
            .scope
            .is_none_or(|scope| meta.is_root == (scope == RunScope::Root))
}
