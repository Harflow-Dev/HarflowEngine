//! Read-only original-writer eligibility and memory-only input-close attribution.
use super::{Error, io, writer_service::Runtime};
use hf_domain::task_runtime::*;
impl Runtime {
    pub(super) fn eligible_idle(&mut self) -> Result<Option<IdleCandidate>, Error> {
        if self.entry.writer().admission.idle_policy().is_none()
            || self.task.is_none()
            || self.input_close_cause.is_some()
            || !self.entry.writer().idle_cancel_clear(io::deadline())?
        {
            return Ok(None);
        }
        let observation = &self.entry.writer().evidence().observation;
        if observation.observation_gap || observation.capture_known_loss {
            return Ok(None);
        }
        let Some(raw) = &self.raw else {
            return Ok(None);
        };
        if raw.is_poisoned() || !raw.is_fully_published() {
            return Ok(None);
        }
        let progress = raw.progress();
        Ok(self
            .stream
            .claude()
            .and_then(|s| s.idle_candidate(progress.stdout_end, progress.stderr_end)))
    }
    pub(super) fn idle_command(&mut self, operation: WriterOperation) -> Result<(), Error> {
        if self.entry.writer().admission.idle_policy().is_none() {
            return Err(Error::Refused);
        }
        let (outcome, candidate) = match operation {
            WriterOperation::CheckIdle {
                stdout_end,
                stderr_end,
            } => {
                let candidate = self
                    .eligible_idle()?
                    .filter(|v| (v.stdout_end, v.stderr_end) == (stdout_end, stderr_end));
                (
                    if candidate.is_some() {
                        WriterOutcome::IdleEligible
                    } else {
                        WriterOutcome::IdleIneligible
                    },
                    candidate,
                )
            }
            WriterOperation::ConfirmIdle(expected) => {
                let candidate = self.eligible_idle()?.filter(|v| *v == expected);
                self.idle_permit = match &candidate {
                    Some(candidate) => Some((self.envelope()?, candidate.clone())),
                    None => None,
                };
                (
                    if candidate.is_some() {
                        WriterOutcome::IdleEligible
                    } else {
                        WriterOutcome::IdleIneligible
                    },
                    candidate,
                )
            }
            WriterOperation::InputClosed { candidate, cause } => {
                let envelope = self.envelope()?;
                record_idle_close(
                    &mut self.idle_permit,
                    &mut self.input_close_cause,
                    &envelope,
                    &candidate,
                    cause,
                )?;
                (WriterOutcome::InputCloseRecorded, None)
            }
            _ => return Err(Error::Refused),
        };
        let raw = self.raw.as_ref().ok_or(Error::Refused)?;
        let progress = raw.progress();
        let source_binding = Some(super::binding::source_binding(
            raw,
            &self.entry.bootstrap().invitation,
        ));
        let (stdout_end, stderr_end) = (progress.stdout_end, progress.stderr_end);
        let acknowledgement = WriterAcknowledgement {
            outcome,
            envelope: self.envelope()?,
            stdout_end,
            stderr_end,
            source_binding,
            close_input: false,
            terminal: false,
        };
        let reply = IdleReply {
            acknowledgement,
            candidate,
        };
        self.send_ack(
            hf_interfaces::task_runtime::encode_idle_reply(&reply).map_err(|_| Error::Refused)?,
        )
    }
}

/// Consumes only an exact original-fence permit; refusal leaves its evidence intact.
pub(super) fn record_idle_close(
    permit: &mut Option<(WriterEnvelope, IdleCandidate)>,
    recorded_cause: &mut Option<InputCloseCause>,
    envelope: &WriterEnvelope,
    candidate: &IdleCandidate,
    cause: InputCloseCause,
) -> Result<(), Error> {
    let matches = permit
        .as_ref()
        .is_some_and(|(expected_envelope, expected_candidate)| {
            expected_envelope == envelope && expected_candidate == candidate
        });
    if !matches
        || recorded_cause.is_some()
        || (cause == InputCloseCause::Natural) != candidate.open_tasks.is_empty()
    {
        return Err(Error::Refused);
    }
    *recorded_cause = Some(cause);
    *permit = None;
    Ok(())
}
