//! Writer terminal publication: settlement validation and the finished-task commit.
use super::{Error, io, task_projection, writer_service::Runtime};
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
enum TerminalMode {
    Ordinary,
    IncidentalStop,
    Natural,
}
impl Runtime {
    fn validate_settlement(&mut self, proof: &SettlementAttestation) -> Result<(), Error> {
        let extra_input = match &self.stream.stop {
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
    /// loss is recorded durably first; otherwise the stream must end on a line boundary.
    fn settled_view(&mut self, proof: &SettlementAttestation) -> Result<SyncedCaptureView, Error> {
        self.validate_settlement(proof)?;
        if !proof.capture_loss.is_loss() {
            self.stream.finish();
        }
        let raw = self.raw.as_mut().ok_or(Error::Refused)?;
        if proof.capture_loss.is_loss() {
            raw.record_known_loss(proof.capture_loss, io::deadline())?;
        }
        if raw.progress().stdout_end != proof.stdout_end
            || raw.progress().stderr_end != proof.stderr_end
        {
            return Err(Error::Refused);
        }
        Ok(raw.view(io::deadline())?)
    }
    fn final_observation(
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
        if self.stream.background.is_some() {
            observation.result = None;
            observation.obligations = hf_domain::task_lifecycle::Completeness::Unknown;
            observation.obligation_witness = None;
        }
        observation.observation_gap |= proof.capture_loss.is_loss()
            || self.stream.malformed()
            || self
                .stream
                .stop
                .as_ref()
                .is_some_and(|stop| stop.confirmed && !stop.qualified());
        observation
    }
    pub(super) fn finish(&mut self, proof: SettlementAttestation, at: &str) -> Result<(), Error> {
        let view = self.settled_view(&proof)?;
        let evidence = self.entry.writer().evidence().clone();
        let observation = self.final_observation(&proof, &evidence.observation);
        if self.stream.background.is_none()
            && evidence.cancel.is_none()
            && clean_diagnostic_observation(&evidence.observation, &observation)
        {
            self.stderr_scanner.finish(proof.stderr_end);
        }
        let (qualified, mode) = if evidence.cancel.is_none() {
            let admission = self.entry.writer().admission.clone();
            match self
                .stream
                .incidental_observation(admission.clone(), &observation)?
            {
                Some(value) => (Some(value), TerminalMode::IncidentalStop),
                None => (
                    self.stream.natural_observation(admission, &observation)?,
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
    fn final_diagnostic(
        &self,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
    ) -> Option<StderrDiagnostic> {
        (mode == TerminalMode::Ordinary
            && self.stream.background.is_none()
            && evidence.cancel.is_none()
            && clean_diagnostic_observation(&evidence.observation, observation))
        .then(|| self.stderr_scanner.diagnostic().cloned())
        .flatten()
    }
    fn commit_final(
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
    fn publish_final(
        &mut self,
        proof: &SettlementAttestation,
        at: &str,
        view: &SyncedCaptureView,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
    ) -> Result<bool, Error> {
        let code = exit_code(proof.exit)?;
        let diagnostic = self.final_diagnostic(evidence, observation, mode);
        let status = match &diagnostic {
            Some(d) => stderr_terminal_status(
                &hf_backends::claude::ClaudeStreamPolicy,
                d,
                observation.exit,
            )
            .map_err(|_| Error::Refused)?,
            None => terminal_status(code, observation, evidence.cancel.is_some()),
        };
        let declaration =
            (mode != TerminalMode::Ordinary).then_some(self.entry.writer().admission.clone());
        let mut task = self.task.as_ref().ok_or(Error::Refused)?.clone();
        let summary = final_summary(&self.stream, observation, evidence, status, mode);
        task_projection::finish(
            &mut task,
            status,
            code,
            at,
            summary.map(|(text, _)| text),
            evidence.cancel.as_ref(),
            &self.intent.metadata,
        )?;
        let facts = task_projection::terminal_facts(&task, code, at, &self.intent.metadata);
        if let Some(diagnostic) = &diagnostic {
            let (header, status) =
                terminal_projection_with_stderr(&facts, diagnostic).map_err(|_| Error::Refused)?;
            task.header = header;
            task.status = status;
        }
        let facts = task_projection::terminal_facts(&task, code, at, &self.intent.metadata);
        let seq = self.stream.next_seq();
        let event = terminal_event(&facts, seq, observation)?;
        let admission = OwnerAttestation {
            binding: evidence.binding.clone(),
            owner: self.entry.bootstrap().owner.clone(),
            previous: &evidence.observation,
            next: observation,
            revision: evidence.revision,
            child: proof.child.clone(),
            declaration,
        };
        let summary_projection =
            summary.map(|(summary, result)| CanonicalTerminalSummaryProjection { summary, result });
        let stderr_projection =
            stderr_projection(diagnostic.as_ref(), evidence, observation, proof);
        let projection: &dyn hf_application::task_runtime::TerminalProjectionValidator =
            match (&stderr_projection, &summary_projection) {
                (Some(projection), _) => projection,
                (_, Some(projection)) => projection,
                _ => &CanonicalTerminalProjection,
            };
        let publication = TerminalPublication {
            task: &task,
            observation,
            event: &event,
            capture: view,
            settlement: &admission,
            projection,
        };
        let committed = Self::commit_final(&mut self.entry, &publication, &admission, mode)?;
        if committed {
            self.task = Some(task);
        }
        Ok(committed)
    }
}
fn stderr_projection<'a>(
    diagnostic: Option<&'a StderrDiagnostic>,
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    proof: &SettlementAttestation,
) -> Option<CanonicalStderrTerminalProjection<'a>> {
    diagnostic.map(|diagnostic| CanonicalStderrTerminalProjection {
        policy: &hf_backends::claude::ClaudeStreamPolicy,
        diagnostic,
        settlement: StderrSettlementFacts {
            previous: &evidence.observation,
            final_observation: observation,
            stdout_end: proof.stdout_end,
            stderr_end: proof.stderr_end,
        },
    })
}
fn clean_diagnostic_observation(
    previous: &ExecutionObservation,
    next: &ExecutionObservation,
) -> bool {
    !previous.capture_known_loss
        && !previous.observation_gap
        && !next.capture_known_loss
        && !next.observation_gap
        && next.drained
        && next.input_closed
}
fn final_summary<'a>(
    stream: &'a super::stream::Stream,
    observation: &ExecutionObservation,
    evidence: &LifecycleEvidence,
    status: &str,
    mode: TerminalMode,
) -> Option<(&'a str, &'a hf_domain::task_lifecycle::ResultWitness)> {
    let candidate_summary = if mode == TerminalMode::Natural {
        observation
            .result
            .as_ref()
            .and_then(|result| stream.natural_summary(result))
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
fn exit_code(exit: ProcessExit) -> Result<i64, Error> {
    match exit {
        ProcessExit::Code(n) => Ok(i64::from(n)),
        ProcessExit::Signal(n) => Ok(-i64::from(n)),
        ProcessExit::Unobserved => Err(Error::Refused),
    }
}
fn terminal_status(code: i64, observation: &ExecutionObservation, cancelled: bool) -> &'static str {
    if cancelled {
        "cancelled"
    } else if code == 0 && observation.result.as_ref().is_some_and(|r| r.success) {
        "completed"
    } else {
        "failed"
    }
}
fn terminal_event(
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
struct OwnerAttestation<'a> {
    binding: hf_domain::task_lifecycle::LifecycleBinding,
    owner: hf_domain::ownership::OwnerClaim,
    previous: &'a ExecutionObservation,
    next: &'a ExecutionObservation,
    revision: u64,
    child: hf_domain::process::ProcessIdentity,
    declaration: Option<super::idle_admission::Admission>,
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
