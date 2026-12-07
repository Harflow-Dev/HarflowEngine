//! Fixture-selected single write through the retained original child's stdin.
use super::{Error, io, owner_runtime::Runtime};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{owner_policy::Requirement, process::ProcessExit, task_runtime::*};
impl Runtime {
    pub(super) fn control_selective_stop(
        &mut self,
        candidate: &IdleCandidate,
    ) -> Result<bool, Error> {
        if self.idle.stop_attempted {
            return Ok(false);
        }
        let selection = if matches!(
            self.entry.admission,
            super::idle_admission::Admission::Declared(BackgroundRequirement::Incidental)
        ) {
            select_stop_target(candidate)?
        } else {
            None
        };
        #[cfg(test)]
        let selection = super::seams::selective_stop_target().or(selection);
        let Some((task_id, request_id)) = selection else {
            return Ok(false);
        };
        if self.idle.stop_attempted
            || self
                .entry
                .admission
                .idle_policy()
                .is_none_or(|p| p.requirement != Requirement::Incidental)
            || !candidate.open_tasks.contains(&task_id)
        {
            return Err(Error::Refused);
        }
        self.idle.stop_attempted = true;
        let intent = self.intent.as_ref().ok_or(Error::Refused)?;
        let prompt = hf_interfaces::task_runtime::encode_live_message(&intent.prompt)
            .map_err(|_| Error::Refused)?;
        if self.input_bytes != prompt.len() as u64 {
            return Err(Error::Refused);
        }
        let frame = hf_interfaces::task_runtime::encode_stop_task(&request_id, &task_id)
            .map_err(|_| Error::Refused)?;
        let digest = hf_storage::Sha256Digest.digest_parts(&[&frame]);
        let registered = self.exchange(WriterOperation::RegisterStop {
            candidate: candidate.clone(),
            task_id,
            request_id: request_id.clone(),
            frame_digest: digest.clone(),
            frame_len: frame.len() as u64,
        })?;
        if registered.outcome == WriterOutcome::StopIneligible {
            return Ok(true);
        }
        if registered.outcome != WriterOutcome::StopRegistered {
            return Err(Error::Refused);
        }
        let fence = self.envelope.clone();
        self.poll_cancel_now()?;
        if self.cancel_is_adopted()
            || self.envelope != fence
            || !self.idle_frontier_clear()?
            || self.agent.as_mut().ok_or(Error::Refused)?.try_wait()? != ProcessExit::Unobserved
        {
            let ack = self.exchange(WriterOperation::AbortStop {
                request_id,
                frame_digest: digest,
                registered_stdout_end: candidate.stdout_end,
                registered_stderr_end: candidate.stderr_end,
            })?;
            if ack.outcome != WriterOutcome::StopAborted {
                return Err(Error::Refused);
            }
            return Ok(true);
        }
        self.write_registered_stop(candidate, &frame, request_id, digest)
    }
    fn write_registered_stop(
        &mut self,
        candidate: &IdleCandidate,
        frame: &[u8],
        request_id: String,
        digest: hf_domain::ownership::Digest,
    ) -> Result<bool, Error> {
        let count = self
            .agent
            .as_mut()
            .ok_or(Error::Refused)?
            .write_stdin(frame, io::deadline())?;
        self.input_bytes = self
            .input_bytes
            .checked_add(count as u64)
            .ok_or(Error::Refused)?;
        if count != frame.len() {
            return Err(Error::Refused);
        }
        let ack = self.exchange(WriterOperation::ConfirmStop {
            request_id,
            frame_digest: digest,
            frame_len: frame.len() as u64,
            registered_stdout_end: candidate.stdout_end,
        })?;
        if ack.outcome != WriterOutcome::StopWritten {
            return Err(Error::Refused);
        }
        Ok(true)
    }
}

/// Conservative single-task selection; operation IDs come only from the OS port.
pub(super) fn select_stop_target(
    candidate: &IdleCandidate,
) -> Result<Option<(String, String)>, Error> {
    use hf_application::ctl::state_inspect::OperationIdPort;
    if candidate.open_tasks.len() != 1 {
        return Ok(None);
    }
    let request = hf_platform::ctl::operation_id::OsOperationIds
        .fresh()
        .ok_or(Error::Refused)?;
    Ok(Some((candidate.open_tasks[0].clone(), request)))
}
