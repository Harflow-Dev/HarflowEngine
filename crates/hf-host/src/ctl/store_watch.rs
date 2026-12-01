//! Root-bound read-only composition preserving one session across the gate and wait.
use super::store_reads::{Snapshot, failure};
use hf_application::{
    ctl::task_reads::{ReadError, StoreFailure, TaskSnapshotPort, WatchOpenPort, WatchSessionPort},
    task_watch::{TaskWatchPort, WatchError},
};
use hf_domain::{
    ctl::{inspect::InspectReason, state_root::StateRoot},
    task_watch::{WatchRequest, WatchResult},
};
use hf_interfaces::watch_codec::WatchJsonCodec;
use hf_storage::Limits;
use hf_storage::OpenWatch;
use hf_storage::RealWatchControl;
use hf_storage::WatchSession;
use std::time::Instant;

pub(super) struct StoreWatch {
    root: StateRoot,
    session: WatchSession<WatchJsonCodec, RealWatchControl>,
}
impl StoreWatch {
    pub(super) fn new(root: &StateRoot) -> Self {
        Self {
            root: root.clone(),
            session: WatchSession::new(
                root.as_str(),
                Limits::default(),
                WatchJsonCodec,
                RealWatchControl::default(),
                hf_platform::lease::shared(),
            ),
        }
    }
}
impl WatchOpenPort for StoreWatch {
    fn open(
        &self,
        root: &StateRoot,
        deadline: Instant,
    ) -> Result<Option<Box<dyn WatchSessionPort + '_>>, WatchError> {
        if root != &self.root {
            return Err(WatchError::StateIncompatible(StoreFailure::Incompatible {
                reason: InspectReason::InfrastructureUnavailable,
                message: "State root cannot be read".into(),
            }));
        }
        Ok(self
            .session
            .open(deadline)?
            .map(|open| Box::new(Session(open)) as Box<dyn WatchSessionPort + '_>))
    }
}
struct Session<'a>(OpenWatch<'a, WatchJsonCodec, RealWatchControl>);
impl TaskWatchPort for Session<'_> {
    fn execute(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        self.0.watch(request, deadline)
    }
}
impl WatchSessionPort for Session<'_> {
    fn with_snapshot(
        &self,
        deadline: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError> {
        let mut inner = Ok(());
        let outcome = self.0.snapshot(deadline, |snapshot| {
            inner = action(&Snapshot(snapshot));
            Ok(())
        });
        // Storage exit checks outrank a captured caller refusal.
        outcome.map_err(|error| ReadError::Store(failure(&error)))?;
        inner
    }
}
