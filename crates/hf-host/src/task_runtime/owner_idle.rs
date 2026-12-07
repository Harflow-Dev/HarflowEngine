//! Original-owner monotonic quiet timer and fresh pre-close frontier checks.
use super::{Error, io, owner_runtime::Runtime};
use hf_domain::{process::ProcessExit, task_runtime::*};
use hf_interfaces::task_runtime::{decode_idle_reply, encode_writer_command};
use std::time::{Duration, Instant};
#[derive(Default)]
pub(super) struct IdleState {
    quiet: Option<(IdleCandidate, Instant)>,
    pub(super) stop_attempted: bool,
}
impl Runtime {
    fn idle_exchange(
        &mut self,
        operation: WriterOperation,
    ) -> Result<Option<IdleCandidate>, Error> {
        let envelope = self.envelope.clone().ok_or(Error::Refused)?;
        let command = WriterCommand {
            envelope: envelope.clone(),
            operation,
        };
        let payload = encode_writer_command(&command).map_err(|_| Error::Refused)?;
        io::send(self.writer_channel()?, io::frame(payload), io::deadline())?;
        let frame = io::receive(self.writer_channel()?, io::deadline())?;
        let reply = decode_idle_reply(io::payload(&frame)?).map_err(|_| Error::Refused)?;
        validate_idle_reply(
            &command,
            reply,
            self.stdout_end,
            self.stderr_end,
            &self.source_binding,
        )
    }

    pub(super) fn idle_frontier_clear(&self) -> Result<bool, Error> {
        let progress = self
            .reader
            .as_ref()
            .ok_or(Error::Refused)?
            .view()
            .snapshot();
        let clean = |s: &hf_platform::process::ReaderStreamStats, end| {
            s.read == end
                && s.enqueued == end
                && s.pending == 0
                && s.discarded == 0
                && s.error.is_none()
                && !s.eof
        };
        Ok(!progress.discard
            && !progress.overflowed
            && clean(&progress.stdout, self.stdout_end)
            && clean(&progress.stderr, self.stderr_end))
    }
    pub(super) fn control_idle(&mut self) -> Result<(), Error> {
        let Some(policy) = self.entry.admission.idle_policy() else {
            return Ok(());
        };
        if self.input_closed || self.cancel_is_adopted() || !self.idle_frontier_clear()? {
            self.idle.quiet = None;
            return Ok(());
        }
        let Some(candidate) = self.idle_exchange(WriterOperation::CheckIdle {
            stdout_end: self.stdout_end,
            stderr_end: self.stderr_end,
        })?
        else {
            self.idle.quiet = None;
            return Ok(());
        };
        if !self.idle_frontier_clear()? {
            self.idle.quiet = None;
            return Ok(());
        }
        let now = Instant::now();
        let since = match &self.idle.quiet {
            Some((previous, since)) if *previous == candidate => *since,
            _ => {
                self.idle.quiet = Some((candidate.clone(), now));
                now
            }
        };
        let elapsed = now.saturating_duration_since(since);
        #[cfg(test)]
        let elapsed = super::seams::quiet_elapsed(elapsed);
        if !candidate.open_tasks.is_empty() && elapsed < Duration::from_millis(policy.idle_millis) {
            return Ok(());
        }
        self.poll_cancel_now()?;
        if self.cancel_is_adopted() || !self.idle_frontier_clear()? {
            self.idle.quiet = None;
            return Ok(());
        }
        let permit = self.idle_exchange(WriterOperation::ConfirmIdle(candidate.clone()))?;
        if permit.as_ref() != Some(&candidate) || !self.idle_frontier_clear()? {
            self.idle.quiet = None;
            return Ok(());
        }
        #[cfg(test)]
        super::seams::owner_hit(super::seams::OwnerPoint::BeforeIdleCloseCheck, self)?;
        // No throttled cancellation observation may carry an old permit into closure.
        let fence = self.envelope.clone();
        self.poll_cancel_now()?;
        if self.cancel_is_adopted()
            || self.envelope != fence
            || !self.idle_frontier_clear()?
            || self.agent.as_mut().ok_or(Error::Refused)?.try_wait()? != ProcessExit::Unobserved
        {
            self.idle.quiet = None;
            return Ok(());
        }
        if !candidate.open_tasks.is_empty() && self.control_selective_stop(&candidate)? {
            self.idle.quiet = None;
            return Ok(());
        }
        let cause = if candidate.open_tasks.is_empty() {
            InputCloseCause::Natural
        } else {
            InputCloseCause::IdleCutoff
        };
        self.agent.as_mut().ok_or(Error::Refused)?.close_stdin();
        self.input_closed = true;
        self.idle.quiet = None;
        self.idle_exchange(WriterOperation::InputClosed { candidate, cause })?;
        Ok(())
    }
}

/// Validates the read-only reply against the exact original-channel command and frontiers.
pub(super) fn validate_idle_reply(
    command: &WriterCommand,
    reply: IdleReply,
    stdout_end: u64,
    stderr_end: u64,
    source_binding: &Option<hf_domain::ownership::Digest>,
) -> Result<Option<IdleCandidate>, Error> {
    let ack = reply.acknowledgement;
    if command.operation.revision_delta(ack.outcome) != Some((0, 0))
        || ack.envelope != command.envelope
        || ack.stdout_end != stdout_end
        || ack.stderr_end != stderr_end
        || &ack.source_binding != source_binding
        || ack.close_input
        || ack.terminal
    {
        return Err(Error::Refused);
    }
    if reply
        .candidate
        .as_ref()
        .is_some_and(|c| c.stdout_end != stdout_end || c.stderr_end != stderr_end)
    {
        return Err(Error::Refused);
    }
    Ok(reply.candidate)
}
