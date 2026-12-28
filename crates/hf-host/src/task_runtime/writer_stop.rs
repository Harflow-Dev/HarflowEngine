//! Exact original-writer registration and full-input confirmation, without durable mutation.
use super::{Error, io, stream_stop::PendingStop, writer_service::Runtime};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{owner_policy::Requirement, task_runtime::*};
impl Runtime {
    pub(super) fn stop_command(
        &mut self,
        operation: WriterOperation,
    ) -> Result<WriterOutcome, Error> {
        if self
            .entry
            .writer()
            .admission
            .idle_policy()
            .is_none_or(|p| p.requirement != Requirement::Incidental)
        {
            return Err(Error::Refused);
        }
        match operation {
            WriterOperation::AbortStop {
                request_id,
                frame_digest,
                registered_stdout_end,
                registered_stderr_end,
            } => self.abort_stop(
                request_id,
                frame_digest,
                registered_stdout_end,
                registered_stderr_end,
            ),
            WriterOperation::RegisterStop {
                candidate,
                task_id,
                request_id,
                frame_digest,
                frame_len,
            } => self.register_stop(candidate, task_id, request_id, frame_digest, frame_len),
            WriterOperation::ConfirmStop {
                request_id,
                frame_digest,
                frame_len,
                registered_stdout_end,
            } => self.confirm_stop(request_id, frame_digest, frame_len, registered_stdout_end),
            _ => Err(Error::Refused),
        }
    }
    fn register_stop(
        &mut self,
        candidate: IdleCandidate,
        task_id: String,
        request_id: String,
        frame_digest: hf_domain::ownership::Digest,
        frame_len: u64,
    ) -> Result<WriterOutcome, Error> {
        let envelope = self.envelope()?;
        if !self.entry.writer().idle_cancel_clear(io::deadline())?
            || self.stream.claude().is_some_and(|s| s.stop.is_some())
            || self.idle_permit.as_ref() != Some(&(envelope.clone(), candidate.clone()))
            || self.eligible_idle()?.as_ref() != Some(&candidate)
            || !candidate.open_tasks.contains(&task_id)
        {
            return Ok(WriterOutcome::StopIneligible);
        }
        let frame = hf_interfaces::task_runtime::encode_stop_task(&request_id, &task_id)
            .map_err(|_| Error::Refused)?;
        if frame.len() as u64 != frame_len
            || hf_storage::Sha256Digest.digest_parts(&[&frame]) != frame_digest
        {
            return Err(Error::Refused);
        }
        let stream = self.stream.claude_mut().ok_or(Error::Refused)?;
        let Some((run, tool)) = stream
            .background
            .as_ref()
            .and_then(|b| b.stop_target(&task_id))
        else {
            return Ok(WriterOutcome::StopIneligible);
        };
        if !stream.seen.contains(&(None, tool.clone())) {
            return Ok(WriterOutcome::StopIneligible);
        }
        stream.stop = Some(PendingStop {
            envelope,
            task: task_id,
            run,
            tool,
            request: request_id,
            digest: frame_digest,
            len: frame_len,
            stdout_end: candidate.stdout_end,
            stderr_end: candidate.stderr_end,
            confirmed: false,
            no_write: false,
            invalid: false,
            ack: false,
            killed: false,
            stopped: false,
        });
        self.idle_permit = None;
        Ok(WriterOutcome::StopRegistered)
    }
    fn confirm_stop(
        &mut self,
        request_id: String,
        frame_digest: hf_domain::ownership::Digest,
        frame_len: u64,
        registered_stdout_end: u64,
    ) -> Result<WriterOutcome, Error> {
        let envelope = self.envelope()?;
        let progress = self.raw.as_ref().ok_or(Error::Refused)?.progress();
        let stop = self
            .stream
            .claude_mut()
            .and_then(|s| s.stop.as_mut())
            .ok_or(Error::Refused)?;
        if stop.confirmed
            || stop.no_write
            || stop.envelope.binding != envelope.binding
            || stop.envelope.owner != envelope.owner
            || stop.envelope.writer != envelope.writer
            || stop.envelope.ownership_revision > envelope.ownership_revision
            || stop.envelope.revision > envelope.revision
            || progress.stdout_end < stop.stdout_end
            || progress.stderr_end < stop.stderr_end
            || stop.request != request_id
            || stop.digest != frame_digest
            || stop.len != frame_len
            || stop.stdout_end != registered_stdout_end
        {
            return Err(Error::Refused);
        }
        stop.confirmed = true;
        Ok(WriterOutcome::StopWritten)
    }
    fn abort_stop(
        &mut self,
        request_id: String,
        frame_digest: hf_domain::ownership::Digest,
        stdout_end: u64,
        stderr_end: u64,
    ) -> Result<WriterOutcome, Error> {
        let envelope = self.envelope()?;
        let stop = self
            .stream
            .claude_mut()
            .and_then(|s| s.stop.as_mut())
            .ok_or(Error::Refused)?;
        if stop.confirmed
            || stop.no_write
            || stop.envelope.binding != envelope.binding
            || stop.envelope.owner != envelope.owner
            || stop.envelope.writer != envelope.writer
            || stop.envelope.ownership_revision > envelope.ownership_revision
            || stop.envelope.revision > envelope.revision
            || stop.request != request_id
            || stop.digest != frame_digest
            || stop.stdout_end != stdout_end
            || stop.stderr_end != stderr_end
        {
            return Err(Error::Refused);
        }
        stop.no_write = true;
        self.idle_permit = None;
        Ok(WriterOutcome::StopAborted)
    }
}
