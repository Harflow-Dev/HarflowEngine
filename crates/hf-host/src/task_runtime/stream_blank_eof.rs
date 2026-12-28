//! Ordinary blank-tail selection after settlement and raw-endpoint validation.
use super::writer_service::Runtime;
use hf_domain::task_runtime::{CaptureLoss, SettlementAttestation};

impl Runtime {
    pub(super) fn finish_blank_tail(&mut self, proof: &SettlementAttestation) -> bool {
        let evidence = self.entry.writer().evidence();
        let observation = &evidence.observation;
        let Some(raw) = self.raw.as_ref() else {
            return false;
        };
        let progress = raw.progress();
        if proof.capture_loss != CaptureLoss::None
            || evidence.cancel.is_some()
            || observation.capture_known_loss
            || observation.observation_gap
            || raw.is_poisoned()
            || !raw.is_fully_published()
            || progress.stdout_end != proof.stdout_end
            || progress.stderr_end != proof.stderr_end
            || observation.stdout_end != proof.stdout_end
            || observation.stderr_end != proof.stderr_end
        {
            return false;
        }
        self.stream
            .claude_mut()
            .is_some_and(|s| s.finish_blank_tail(proof.stdout_end))
    }
}
