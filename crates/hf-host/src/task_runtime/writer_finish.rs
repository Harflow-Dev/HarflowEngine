//! Writer terminal publication: settlement validation and the finished-task commit.
use super::{Error, io, writer_service::Runtime};
use hf_application::task_runtime::{InvalidIntent, TerminalAdmission, TerminalProjectionFacts};
use hf_domain::{
    launch_options::StdinShape,
    process::ProcessExit,
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    task_runtime::*,
};
use hf_interfaces::task_runtime::*;
use hf_platform::task_runtime::raw::SyncedCaptureView;
use hf_storage::{EventAppend, TerminalPublication};
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalMode {
    Ordinary,
    IncidentalStop,
    Natural,
}
impl Runtime {
    fn validate_settlement(&mut self, proof: &SettlementAttestation) -> Result<(), Error> {
        let extra_input = match self.stream.claude().and_then(|s| s.stop.as_ref()) {
            Some(stop) if stop.confirmed => stop.len,
            Some(_) => 0,
            None => 0,
        };
        // Bytes the pipe accepted: the live line and stop frames, at most the one-shot prompt
        // (the child may close its input early), or none for a positional prompt.
        let expected = match self.entry.writer().admission.launch().1 {
            StdinShape::Live => {
                let line = encode_live_message(&self.intent.prompt).map_err(|_| Error::Refused)?;
                proof.input_bytes == line.len() as u64 + extra_input
            }
            StdinShape::PipeOnce => proof.input_bytes <= self.intent.prompt.len() as u64,
            StdinShape::Positional => proof.input_bytes == 0,
        };
        if self.entry.writer().evidence().ownership.child.as_ref() != Some(&proof.child)
            || !expected
        {
            return Err(Error::Refused);
        }
        if self.raw.as_ref().is_none_or(|raw| {
            super::binding::source_binding(raw, &self.entry.bootstrap().invitation)
                != proof.source_binding
        }) {
            return Err(Error::Refused);
        }
        Ok(())
    }
    /// Validates the settlement and returns the synced capture view it covers. A capture
    /// loss is recorded durably first; parser finalization follows immutable EOF selection.
    fn settled_view(&mut self, proof: &SettlementAttestation) -> Result<SyncedCaptureView, Error> {
        self.validate_settlement(proof)?;
        let raw = self.raw.as_mut().ok_or(Error::Refused)?;
        if proof.capture_loss.is_loss() {
            raw.record_known_loss(proof.capture_loss, io::deadline())?;
        }
        if raw.progress().stdout_end != proof.stdout_end
            || raw.progress().stderr_end != proof.stderr_end
        {
            return Err(Error::Refused);
        }
        let view = raw.view(io::deadline())?;
        Ok(view)
    }
    pub(super) fn final_observation(
        &self,
        proof: &SettlementAttestation,
        previous: &ExecutionObservation,
    ) -> ExecutionObservation {
        let mut observation = previous.clone();
        observation.exit = proof.exit;
        observation.drained = true;
        observation.input_closed = true;
        if proof.capture_loss.is_loss() {
            observation.capture_known_loss = true;
        }
        if self.stream.background() {
            observation.result = None;
            observation.obligations = hf_domain::task_lifecycle::Completeness::Unknown;
            observation.obligation_witness = None;
        }
        observation.observation_gap |= proof.capture_loss.is_loss()
            || self.stream.malformed()
            || self
                .stream
                .claude()
                .and_then(|s| s.stop.as_ref())
                .is_some_and(|stop| stop.confirmed && !stop.qualified());
        observation
    }
    pub(super) fn finish(&mut self, proof: SettlementAttestation, at: &str) -> Result<(), Error> {
        let view = self.settled_view(&proof)?;
        if self.finish_eof_result(&proof, at, &view)? {
            self.raw
                .as_mut()
                .ok_or(Error::Refused)?
                .acknowledge(&view)?;
            self.terminal = true;
            return Ok(());
        }
        if !proof.capture_loss.is_loss() && !self.finish_blank_tail(&proof) {
            self.stream.finish();
        }
        let evidence = self.entry.writer().evidence().clone();
        let observation = self.final_observation(&proof, &evidence.observation);
        let clean_diagnostic = !self.stream.background()
            && evidence.cancel.is_none()
            && super::terminal_diagnostic::clean_diagnostic_observation(
                &evidence.observation,
                &observation,
            );
        if clean_diagnostic || (self.stream.claude().is_none() && !observation.capture_known_loss) {
            self.stderr_scanner.finish(proof.stderr_end);
        }
        if clean_diagnostic && self.diagnostic.is_none() {
            self.diagnostic = self.stderr_scanner.diagnostic().cloned();
        }
        let (qualified, mode) =
            if let Some(stream) = self.stream.claude().filter(|_| evidence.cancel.is_none()) {
                let admission = self.entry.writer().admission.clone();
                match stream.incidental_observation(admission.clone(), &observation)? {
                    Some(value) => (Some(value), TerminalMode::IncidentalStop),
                    None => (
                        stream.natural_observation(admission, &observation)?,
                        TerminalMode::Natural,
                    ),
                }
            } else {
                (None, TerminalMode::Ordinary)
            };
        let committed = match qualified {
            Some(ref qualified) => {
                self.publish_final(&proof, at, &view, &evidence, qualified, mode)?
            }
            None => false,
        };
        if !committed {
            self.publish_final(
                &proof,
                at,
                &view,
                &evidence,
                &observation,
                TerminalMode::Ordinary,
            )?;
        }
        self.raw
            .as_mut()
            .ok_or(Error::Refused)?
            .acknowledge(&view)?;
        self.terminal = true;
        Ok(())
    }
    pub(super) fn commit_final(
        entry: &mut super::WriterEntry,
        publication: &TerminalPublication<'_>,
        admission: &OwnerAttestation<'_>,
        mode: TerminalMode,
    ) -> Result<bool, Error> {
        Ok(match mode {
            TerminalMode::IncidentalStop => {
                entry
                    .writer()
                    .finish_incidental(publication, admission, io::deadline())?
            }
            TerminalMode::Natural => {
                entry
                    .writer()
                    .finish_natural(publication, admission, io::deadline())?
            }
            TerminalMode::Ordinary => {
                entry.writer().finish(publication, io::deadline())?;
                true
            }
        })
    }
}
pub(super) fn final_summary<'a>(
    stream: &'a super::agent_stream::AgentStream,
    observation: &ExecutionObservation,
    evidence: &LifecycleEvidence,
    status: &str,
    mode: TerminalMode,
) -> Option<(&'a str, &'a hf_domain::task_lifecycle::ResultWitness)> {
    let candidate_summary = if mode == TerminalMode::Natural {
        observation
            .result
            .as_ref()
            .and_then(|result| stream.claude()?.natural_summary(result))
    } else {
        stream.summary()
    };
    candidate_summary.filter(|(_, result)| {
        matches!(status, "completed" | "cancelled")
            && result.success
            && (if mode == TerminalMode::Natural {
                observation.result.as_ref()
            } else {
                evidence.observation.result.as_ref()
            }) == Some(*result)
    })
}
pub(super) fn exit_code(exit: ProcessExit) -> Result<i64, Error> {
    match exit {
        ProcessExit::Code(n) => Ok(i64::from(n)),
        ProcessExit::Signal(n) => Ok(-i64::from(n)),
        ProcessExit::Unobserved => Err(Error::Refused),
    }
}
pub(super) fn terminal_status(
    code: i64,
    observation: &ExecutionObservation,
    cancelled: bool,
) -> &'static str {
    if cancelled {
        "cancelled"
    } else if code == 0 && observation.result.as_ref().is_some_and(|r| r.success) {
        "completed"
    } else {
        "failed"
    }
}
pub(super) fn terminal_event(
    facts: &TerminalProjectionFacts<'_>,
    seq: u64,
    observation: &ExecutionObservation,
) -> Result<EventAppend, Error> {
    let body = task_finished_observed(facts, seq, observation).map_err(|_| Error::Refused)?;
    Ok(EventAppend {
        seq,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    })
}
// Constructed only after a qualified, strictly fenced command from the retained original
// owner. The owner creates Finish exclusively after platform settlement qualification.
pub(super) struct OwnerAttestation<'a> {
    pub(super) binding: hf_domain::task_lifecycle::LifecycleBinding,
    pub(super) owner: hf_domain::ownership::OwnerClaim,
    pub(super) previous: &'a ExecutionObservation,
    pub(super) next: &'a ExecutionObservation,
    pub(super) revision: u64,
    pub(super) child: hf_domain::process::ProcessIdentity,
    pub(super) declaration: Option<super::idle_admission::Admission>,
}
impl TerminalAdmission for OwnerAttestation<'_> {
    fn admit(&self, e: &LifecycleEvidence, o: &ExecutionObservation) -> Result<(), InvalidIntent> {
        if e.binding != self.binding
            || e.ownership.owner.as_ref() != Some(&self.owner)
            || &e.observation != self.previous
            || o != self.next
            || e.revision != self.revision
            || e.ownership.child.as_ref() != Some(&self.child)
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}

impl hf_application::task_runtime::IncidentalStopAdmission for OwnerAttestation<'_> {
    fn admit(&self, e: &LifecycleEvidence, o: &ExecutionObservation) -> Result<(), InvalidIntent> {
        let declaration = self.declaration.as_ref().ok_or(InvalidIntent)?;
        if declaration
            .idle_policy()
            .is_none_or(|p| p.requirement != hf_domain::owner_policy::Requirement::Incidental)
        {
            return Err(InvalidIntent);
        }
        let invitation = declaration
            .decode(&e.ownership.request.payload)
            .map_err(|_| InvalidIntent)?;
        if invitation.binding != e.binding {
            return Err(InvalidIntent);
        }
        TerminalAdmission::admit(self, e, o)
    }
}

impl hf_application::task_runtime::NaturalResultAdmission for OwnerAttestation<'_> {
    fn admit(&self, e: &LifecycleEvidence, o: &ExecutionObservation) -> Result<(), InvalidIntent> {
        let declaration = self.declaration.as_ref().ok_or(InvalidIntent)?;
        if !declaration.incidental() {
            return Err(InvalidIntent);
        }
        let invitation = declaration
            .decode(&e.ownership.request.payload)
            .map_err(|_| InvalidIntent)?;
        if invitation.binding != e.binding {
            return Err(InvalidIntent);
        }
        TerminalAdmission::admit(self, e, o)
    }
}
