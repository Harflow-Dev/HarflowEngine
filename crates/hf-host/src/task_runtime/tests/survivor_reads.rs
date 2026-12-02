//! Scripted read ports for the host's cancel reporting read: only the guard queries and the
//! reporting binding answer; every other query fails as busy.
use hf_application::{
    ctl::{
        state_inspect::RootClass,
        task_reads::{
            EventFailure, FeedPort, HistoryPort, Namespace, NamespaceFailure, PendingBinding,
            PendingBudget, PendingLimits, PendingPort, ProcessViewPort, ReadError, RootPort,
            ScanBatch, ScanFailure, StoreFailure, TaskSnapshotPort, TaskStorePort, ViewFailure,
        },
    },
    event_read::EventReadResult,
};
use hf_domain::{
    ctl::{
        caller::{PidObservation, ProcessView},
        continuation_stop::StopRow,
        feed::FeedSource,
        history::{ArtifactItem, LogObject, ManifestHead, StoredPrompt},
        pending::LaunchFacts,
        state_root::StateRoot,
        statistics::GenerationEntry,
        task_rows::{BatchQuery, CallerRow, TaskRecord, TaskSummary, UnobservedRow},
    },
    event_read::{CaptureState, EventQuery},
    survivor::ReportingBinding,
    task_read::{Lookup, TaskId},
};
use std::{cell::RefCell, time::Instant};

pub(super) struct Scripted {
    pub(super) binding: Option<ReportingBinding>,
    /// Unfinished tasks of the caller's session, and what the process table says of them.
    pub(super) callers: Vec<CallerRow>,
    pub(super) seen: PidObservation,
    pub(super) asked: RefCell<Vec<String>>,
}

impl Scripted {
    pub(super) fn new(binding: Option<ReportingBinding>) -> Self {
        Self {
            binding,
            callers: Vec::new(),
            seen: PidObservation::Absent,
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl RootPort for Scripted {
    fn classify(&self, _: &StateRoot) -> RootClass {
        RootClass::MarkedStore
    }
}
impl ProcessViewPort for Scripted {
    fn view(&self, _: Instant) -> Result<ProcessView, ViewFailure> {
        Ok(ProcessView {
            pid: 500,
            session: 77,
            ancestors: vec![400],
        })
    }
    fn observe(&self, _: u32) -> PidObservation {
        self.seen.clone()
    }
}
impl TaskStorePort for Scripted {
    fn with_snapshot(
        &self,
        _: &StateRoot,
        _: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError> {
        action(self)
    }
}

const BUSY: StoreFailure = StoreFailure::Busy;

impl TaskSnapshotPort for Scripted {
    fn reporting_binding(&self, id: &TaskId) -> Option<ReportingBinding> {
        self.asked.borrow_mut().push(id.as_str().to_owned());
        self.binding.clone()
    }
    fn damaged(&self) -> Result<bool, StoreFailure> {
        Ok(false)
    }
    fn related_callers(
        &self,
        _: i64,
        _: &[u32],
        _: Option<usize>,
    ) -> Result<Vec<CallerRow>, StoreFailure> {
        Ok(self.callers.clone())
    }
    fn lookup(&self, _: &TaskId) -> Result<Lookup, StoreFailure> {
        Err(BUSY)
    }
    fn summaries(&self, _: &[TaskId]) -> Result<Vec<TaskSummary>, StoreFailure> {
        Err(BUSY)
    }
    fn record(&self, _: &TaskId) -> Result<Option<TaskRecord>, StoreFailure> {
        Err(BUSY)
    }
    fn record_with_stop(&self, _: &TaskId) -> Result<Option<(TaskRecord, StopRow)>, StoreFailure> {
        Err(BUSY)
    }
    fn batch(&self, _: &BatchQuery) -> Result<Vec<TaskRecord>, StoreFailure> {
        Err(BUSY)
    }
    fn unobserved_count(&self) -> Result<u64, StoreFailure> {
        Err(BUSY)
    }
    fn unobserved_rows(
        &self,
        _: Option<(i64, String)>,
        _: usize,
    ) -> Result<Vec<UnobservedRow>, StoreFailure> {
        Err(BUSY)
    }
    fn cursor_scope(
        &self,
        _: bool,
        _: Option<&str>,
        _: Option<&TaskId>,
    ) -> Result<String, StoreFailure> {
        Err(BUSY)
    }
}
impl HistoryPort for Scripted {
    fn event_page(&self, _: &EventQuery) -> Result<EventReadResult, EventFailure> {
        Err(EventFailure::Expired)
    }
    fn event_change_token(&self, _: &TaskRecord, _: &LogObject) -> Result<String, StoreFailure> {
        Err(BUSY)
    }
    fn foreign_cursor_binds(&self, _: &TaskId, _: &[String], _: &str, _: &str) -> bool {
        false
    }
    fn prompt(&self, _: &TaskId, _: usize) -> Result<Option<StoredPrompt>, StoreFailure> {
        Err(BUSY)
    }
    fn artifact_manifest(&self, _: &TaskId) -> Result<Option<ManifestHead>, StoreFailure> {
        Err(BUSY)
    }
    fn artifact_items(
        &self,
        _: &TaskId,
        _: usize,
        _: usize,
    ) -> Result<Vec<ArtifactItem>, StoreFailure> {
        Err(BUSY)
    }
    fn continuation_link(&self, _: &TaskId) -> Result<Option<Option<TaskId>>, StoreFailure> {
        Err(BUSY)
    }
    fn recent_event_bodies(&self, _: &TaskId) -> Result<Vec<Vec<u8>>, StoreFailure> {
        Err(BUSY)
    }
    fn workflow_builder(&self, _: &TaskId) -> Result<bool, StoreFailure> {
        Err(BUSY)
    }
}
impl FeedPort for Scripted {
    fn stream_capture(&self, _: &TaskId) -> Result<Option<CaptureState>, StoreFailure> {
        Err(BUSY)
    }
    fn feed_sources(&self, _: &str, _: usize) -> Result<Vec<FeedSource>, StoreFailure> {
        Err(BUSY)
    }
    fn feed_source(&self, _: &str) -> Result<Option<FeedSource>, StoreFailure> {
        Err(BUSY)
    }
    fn history_rows(&self, _: usize) -> Result<usize, StoreFailure> {
        Err(BUSY)
    }
    fn valid_rows(&self, _: usize) -> Result<usize, StoreFailure> {
        Err(BUSY)
    }
    fn statistics_batch(&self, _: Option<&str>, _: Instant) -> Result<ScanBatch, ScanFailure> {
        Err(ScanFailure::Store(BUSY))
    }
    fn statistics_generation(&self, _: &[GenerationEntry]) -> Result<String, StoreFailure> {
        Err(BUSY)
    }
}
impl PendingPort for Scripted {
    fn pending_binding(&self, _: &str) -> Result<PendingBinding, StoreFailure> {
        Err(BUSY)
    }
    fn candidates_checked(
        &self,
        _: &PendingBudget,
        _: &PendingLimits,
    ) -> Result<bool, StoreFailure> {
        Err(BUSY)
    }
    fn pending_namespace(&self, _: &PendingLimits) -> Result<Namespace, NamespaceFailure> {
        Err(NamespaceFailure::Store(BUSY))
    }
    fn launch_name_exists(&self, _: &str) -> Result<bool, StoreFailure> {
        Err(BUSY)
    }
    fn next_launch_name(&self, _: Option<&str>) -> Result<Option<String>, StoreFailure> {
        Err(BUSY)
    }
    fn record_size(&self, _: &TaskId) -> Result<Option<u64>, StoreFailure> {
        Err(BUSY)
    }
    fn pending_row(&self, _: &TaskId) -> Result<Option<LaunchFacts>, StoreFailure> {
        Err(BUSY)
    }
}
