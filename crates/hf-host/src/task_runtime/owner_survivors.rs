use super::{Error, owner_runtime::Runtime};
use hf_domain::task_runtime::{WriterOperation, WriterOutcome};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Survivors {
    discovery: hf_platform::process::SurvivorDiscovery,
    next_scan: Option<Instant>,
    archive: Option<Vec<u8>>,
    pending: bool,
}

impl Runtime {
    pub(super) fn collect_survivors(&mut self) -> Result<(), Error> {
        let now = Instant::now();
        if self.survivors.next_scan.is_some_and(|next| now < next) {
            return Ok(());
        }
        self.survivors.next_scan = Some(now + Duration::from_millis(500));
        let Some(root) = self
            .agent
            .as_ref()
            .and_then(|child| child.registered_identity())
        else {
            return Ok(());
        };
        let binding = &self.envelope.as_ref().ok_or(Error::Refused)?.binding;
        let (fresh, truncated) = self
            .survivors
            .discovery
            .discover(root, now + Duration::from_millis(60));
        if self.survivors.archive.is_none() && fresh.is_empty() && !truncated {
            return Ok(());
        }
        if let Some(archive) = hf_interfaces::survivor::extend_archive_with_coverage(
            self.survivors.archive.as_deref(),
            root,
            binding.attempt.as_str(),
            fresh,
            truncated,
        ) {
            self.survivors.archive = Some(archive);
            self.survivors.pending = true;
        }
        if self.survivors.pending
            && let Some(archive) = self.survivors.archive.clone()
        {
            let outcome = self
                .exchange(WriterOperation::SurvivorEvidence(archive))?
                .outcome;
            self.survivors.pending = outcome == WriterOutcome::SurvivorSkipped;
        }
        Ok(())
    }
}
