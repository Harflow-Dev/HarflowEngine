//! Report-only survivor evidence kept by the original owner. Nothing here signals a
//! descendant. Discovery runs only while the original child is live; at exit the owner
//! records one marker and never attributes a process again.
use super::{Error, owner_runtime::Runtime};
use hf_domain::{
    process::{ProcessExit, ProcessIdentity},
    task_runtime::{WriterOperation, WriterOutcome},
};
use hf_interfaces::survivor::{Coverage, extend_archive_with, record_final_scan};
use hf_platform::process::Discovery;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DISCOVERY_DEADLINE: Duration = Duration::from_millis(60);

fn scan_now() -> Instant {
    #[cfg(test)]
    if let Some(now) = super::seams::survivor_scan_now() {
        return now;
    }
    Instant::now()
}

#[derive(Default)]
pub(super) struct Survivors {
    discovery: hf_platform::process::SurvivorDiscovery,
    next_scan: Option<Instant>,
    archive: Option<Vec<u8>>,
    pending: bool,
    finalized: bool,
}

impl Runtime {
    /// The periodic scan, called after the tick observed a live child.
    pub(super) fn collect_survivors(&mut self) -> Result<(), Error> {
        if self
            .survivors
            .next_scan
            .is_some_and(|next| scan_now() < next)
        {
            return Ok(());
        }
        match self.discover_survivors()? {
            Some(found) => self.record_discovery(found),
            None => Ok(()),
        }
    }

    /// Discovers in memory only: nothing is stored or exchanged here, so a signal that
    /// follows is never delayed by reporting. Gated on the owned child's current state:
    /// once it has exited or was reaped there is no discovery (macOS reparents its
    /// descendants to launchd at exit, so no ancestry from the child remains), and none
    /// after the final marker.
    pub(super) fn discover_survivors(&mut self) -> Result<Option<Discovery>, Error> {
        if self.survivors.finalized {
            return Ok(None);
        }
        let agent = self.agent.as_mut().ok_or(Error::Refused)?;
        if agent.try_wait()? != ProcessExit::Unobserved {
            return Ok(None);
        }
        // Any live discovery (periodic or at a cancel signal) defers the next periodic scan.
        self.survivors.next_scan = Some(scan_now() + Duration::from_millis(500));
        #[cfg(test)]
        {
            super::seams::owner_hit(super::seams::OwnerPoint::BeforeDiscover, self)?;
            if let Some(found) = super::seams::survivor_discovery() {
                return Ok(Some(found));
            }
        }
        let agent = self.agent.as_mut().ok_or(Error::Refused)?;
        let deadline = Instant::now() + DISCOVERY_DEADLINE;
        Ok(self.survivors.discovery.discover_live(agent, deadline)?)
    }

    /// Extends the in-memory archive with a discovery and publishes it.
    pub(super) fn record_discovery(&mut self, found: Discovery) -> Result<(), Error> {
        let Some((root, attempt)) = self.survivor_target() else {
            return Ok(());
        };
        let coverage = Coverage {
            truncated: found.truncated,
            incomplete: found.incomplete,
        };
        if self.survivors.archive.is_none()
            && found.items.is_empty()
            && coverage == Coverage::default()
        {
            return Ok(());
        }
        let previous = self.survivors.archive.as_deref();
        if let Some(archive) = extend_archive_with(previous, &root, &attempt, found.items, coverage)
        {
            self.survivors.archive = Some(archive);
            self.survivors.pending = true;
        }
        self.publish_survivors()
    }

    /// Sends the archive when it is unpublished. An acknowledged skip keeps it pending for
    /// the next scan; any other failure follows the owner's existing handling.
    fn publish_survivors(&mut self) -> Result<(), Error> {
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

    /// Records, once and before the terminal publication, that the original child exited.
    /// The marker is not an observation: no discovery and no leaf refresh happen, and an
    /// archive that cannot hold it validly is left as it was (reads then report that the
    /// final scan was not recorded). A skipped publication never blocks the terminal.
    pub(super) fn final_scan(&mut self) -> Result<(), Error> {
        if std::mem::replace(&mut self.survivors.finalized, true) {
            return Ok(());
        }
        let (Some((root, attempt)), Some(now)) = (self.survivor_target(), micros_now()) else {
            return Ok(());
        };
        let previous = self.survivors.archive.as_deref();
        if let Some(archive) = record_final_scan(previous, &root, &attempt, now) {
            self.survivors.archive = Some(archive);
            self.survivors.pending = true;
            self.publish_survivors()?;
            #[cfg(test)]
            super::seams::owner_hit(super::seams::OwnerPoint::AfterFinalScan, self)?;
        } else if self.survivors.pending {
            // The marker cannot be recorded: still flush what was recorded before exit.
            self.publish_survivors()?;
        }
        Ok(())
    }

    fn survivor_target(&self) -> Option<(ProcessIdentity, String)> {
        let root = self.agent.as_ref()?.registered_identity()?.clone();
        let attempt = self.envelope.as_ref()?.binding.attempt.as_str().to_owned();
        Some((root, attempt))
    }
}

fn micros_now() -> Option<u64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_micros()).ok()
}
