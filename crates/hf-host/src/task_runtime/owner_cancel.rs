//! Original-owner polling and bounded direct-child signal escalation.
use super::{Error, io, owner_runtime::Runtime};
use hf_domain::{
    process::ProcessExit,
    task_runtime::{WriterOperation, WriterOutcome},
};
use hf_platform::process::{MacIdentity, OwnedSignal, SignalOutcome};
use std::time::{Duration, Instant};

pub(super) struct CancelState {
    last_poll: Instant,
    adopted_at: Option<Instant>,
    terminated: bool,
    killed: bool,
    outcomes: Vec<SignalOutcome>,
}
impl CancelState {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_poll: now,
            adopted_at: None,
            terminated: false,
            killed: false,
            outcomes: Vec::new(),
        }
    }
    #[cfg(test)]
    pub(super) fn adopted_at_for_test(&self) -> Option<Instant> {
        self.adopted_at
    }
}
impl Runtime {
    pub(super) fn cancel_is_adopted(&self) -> bool {
        self.cancel.adopted_at.is_some()
    }
    pub(super) fn poll_cancel_now(&mut self) -> Result<(), Error> {
        if self.cancel.adopted_at.is_none() {
            let ack = self.exchange(WriterOperation::PollCancel)?;
            self.cancel.last_poll = Instant::now();
            if ack.outcome == WriterOutcome::Adopted {
                self.cancel.adopted_at = Some(Instant::now());
            }
        }
        Ok(())
    }
    /// Called only after the current tick observed a live child and committed its batch.
    pub(super) fn control_cancel(&mut self, now: Instant) -> Result<(), Error> {
        if self.cancel.adopted_at.is_none()
            && now.saturating_duration_since(self.cancel.last_poll) >= Duration::from_millis(100)
        {
            self.cancel.last_poll = now;
            #[cfg(test)]
            super::seams::owner_hit(super::seams::OwnerPoint::BeforeCancelPoll, self)?;
            let ack = self.exchange(WriterOperation::PollCancel)?;
            if ack.outcome == WriterOutcome::Adopted {
                self.cancel.adopted_at = Some(Instant::now());
                #[cfg(test)]
                super::seams::owner_hit(super::seams::OwnerPoint::AfterCancelAdopted, self)?;
            }
        }
        let Some(adopted_at) = self.cancel.adopted_at else {
            return Ok(());
        };
        // Adoption may race a natural exit. Its intent remains authoritative, but no
        // signal is attempted against a child whose exit the owner has observed.
        let agent = self.agent.as_mut().ok_or(Error::Refused)?;
        if agent.try_wait()? != ProcessExit::Unobserved {
            return Ok(());
        }
        let signal = if !self.cancel.terminated {
            self.cancel.terminated = true;
            OwnedSignal::Terminate
        } else if !self.cancel.killed
            && now.saturating_duration_since(adopted_at) >= Duration::from_secs(5)
        {
            self.cancel.killed = true;
            OwnedSignal::Kill
        } else {
            return Ok(());
        };
        let child = agent.registered_identity().cloned().ok_or(Error::Refused)?;
        // Reporting never precedes or suppresses the signal: discovery stays in memory
        // (bounded by its own deadline) and its result is published only afterwards.
        let found = self.discover_survivors()?;
        let outcome = self.cancel_signal(&child, signal)?;
        self.cancel.outcomes.push(outcome);
        #[cfg(test)]
        super::seams::owner_hit(super::seams::OwnerPoint::AfterCancelSignal, self)?;
        match found {
            Some(found) => self.record_discovery(found),
            None => Ok(()),
        }
    }
    fn cancel_signal(
        &mut self,
        child: &hf_domain::process::ProcessIdentity,
        signal: OwnedSignal,
    ) -> Result<SignalOutcome, Error> {
        #[cfg(test)]
        if let Some(outcome) = super::seams::cancel_signal(child, signal) {
            return Ok(outcome?);
        }
        Ok(self.agent.as_mut().ok_or(Error::Refused)?.request_signal(
            child,
            &MacIdentity,
            signal,
            io::deadline(),
        )?)
    }
}
