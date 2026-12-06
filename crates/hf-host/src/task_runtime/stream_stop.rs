//! Memory-only evidence for one registered original-stream selective stop.
use super::stream::Fault;
use hf_domain::{ownership::Digest, task_runtime::WriterEnvelope};
use hf_interfaces::claude_ndjson::{BackgroundFrame, BackgroundKind};
pub(super) struct PendingStop {
    pub(super) envelope: WriterEnvelope,
    pub(super) task: String,
    pub(super) run: String,
    pub(super) tool: String,
    pub(super) request: String,
    pub(super) digest: Digest,
    pub(super) len: u64,
    pub(super) stdout_end: u64,
    pub(super) stderr_end: u64,
    pub(super) confirmed: bool,
    pub(super) no_write: bool,
    pub(super) invalid: bool,
    pub(super) ack: bool,
    pub(super) killed: bool,
    pub(super) stopped: bool,
}
impl PendingStop {
    pub(super) fn qualified(&self) -> bool {
        !self.no_write && !self.invalid && self.confirmed && self.ack && self.killed && self.stopped
    }
    pub(super) fn acknowledge(&mut self, request: &str, start: u64) -> Result<(), Fault> {
        if self.no_write || start < self.stdout_end || self.request != request || self.ack {
            return Err(Fault::Malformed);
        }
        self.ack = true;
        Ok(())
    }
    pub(super) fn observe(&mut self, frame: &BackgroundFrame, start: u64) -> Result<(), Fault> {
        if self.no_write || self.invalid || frame.task_id != self.task {
            return Ok(());
        }
        if start < self.stdout_end || frame.run_id.as_ref() != Some(&self.run) {
            self.invalid = true;
            return Ok(());
        }
        match frame.kind {
            BackgroundKind::Progress => (),
            BackgroundKind::UpdateKilled if !self.killed => self.killed = true,
            BackgroundKind::NotificationStopped
                if !self.stopped && frame.tool_use_id.as_ref() == Some(&self.tool) =>
            {
                self.stopped = true
            }
            _ => self.invalid = true,
        }
        Ok(())
    }
}
