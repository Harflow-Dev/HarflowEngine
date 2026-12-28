//! Atomic usage and terminal publication for one strictly admitted EOF result.
use super::{
    Error, io,
    stream_eof_result::EofResultCandidate,
    task_projection,
    writer_finish::{OwnerAttestation, terminal_event},
    writer_service::Runtime,
};
use hf_application::task_runtime::{EofResultAdmission, EofResultUsage, InvalidIntent};
use hf_domain::{process::ProcessExit, task_lifecycle::*, task_runtime::*};
use hf_interfaces::task_runtime::*;
use hf_platform::task_runtime::raw::SyncedCaptureView;

impl Runtime {
    pub(super) fn finish_eof_result(
        &mut self,
        proof: &SettlementAttestation,
        at: &str,
        view: &SyncedCaptureView,
    ) -> Result<bool, Error> {
        let Some(stream) = self.stream.claude() else {
            return Ok(false);
        };
        let evidence = self.entry.writer().evidence().clone();
        let previous = &evidence.observation;
        let raw = self.raw.as_ref().ok_or(Error::Refused)?;
        if proof.capture_loss.is_loss()
            || evidence.cancel.is_some()
            || previous.capture_known_loss
            || previous.observation_gap
            || previous.result.is_some()
            || previous.omitted_events != 0
            || previous.exit != ProcessExit::Unobserved
            || previous.drained
            || proof.exit != ProcessExit::Code(0)
            || raw.is_poisoned()
            || !raw.is_fully_published()
            || previous.stdout_end != proof.stdout_end
            || previous.stderr_end != proof.stderr_end
        {
            return Ok(false);
        }
        let proposed = self.final_observation(proof, previous);
        if !super::terminal_diagnostic::clean_diagnostic_observation(previous, &proposed) {
            return Ok(false);
        }
        let Some(candidate) = stream.peek_eof_result(proof.stdout_end, at) else {
            return Ok(false);
        };
        // EOF diagnostics must win before any result publication enters storage.
        self.stderr_scanner.finish(proof.stderr_end);
        if self.diagnostic.is_none() {
            self.diagnostic = self.stderr_scanner.diagnostic().cloned();
        }
        if self.diagnostic.is_some()
            || previous
                .normalized_event_bytes
                .checked_add(candidate.usage.raw_len + 1)
                .is_none_or(|n| n > 64 * 1024 * 1024 - 131_072)
        {
            return Ok(false);
        }
        self.publish_eof_result(proof, at, view, &evidence, candidate)?;
        Ok(true)
    }
    fn publish_eof_result(
        &mut self,
        proof: &SettlementAttestation,
        at: &str,
        view: &SyncedCaptureView,
        evidence: &LifecycleEvidence,
        candidate: EofResultCandidate,
    ) -> Result<(), Error> {
        let mut observation = self.final_observation(proof, &evidence.observation);
        observation.result = Some(candidate.result.clone());
        observation.event_projection_truncated |= candidate.truncated;
        let mut task = self.task.as_ref().ok_or(Error::Refused)?.clone();
        task_projection::finish(
            &mut task,
            task_projection::FinishProjection::Ordinary("completed".into()),
            0,
            at,
            candidate.summary.as_deref(),
            None,
            &self.intent.metadata,
        )?;
        let facts = task_projection::terminal_facts(&task, 0, at, &self.intent.metadata);
        let event = terminal_event(
            &facts,
            candidate.usage.seq.checked_add(1).ok_or(Error::Refused)?,
            &observation,
        )?;
        let settlement = OwnerAttestation {
            binding: evidence.binding.clone(),
            owner: self.entry.bootstrap().owner.clone(),
            previous: &evidence.observation,
            next: &observation,
            revision: evidence.revision,
            child: proof.child.clone(),
            declaration: None,
        };
        let summary_projection =
            candidate
                .summary
                .as_deref()
                .map(|summary| CanonicalTerminalSummaryProjection {
                    summary,
                    result: &candidate.result,
                });
        let projection: &dyn hf_application::task_runtime::TerminalProjectionValidator =
            summary_projection
                .as_ref()
                .map_or(&CanonicalTerminalProjection as _, |p| p as _);
        let publication = hf_storage::TerminalPublication {
            task: &task,
            observation: &observation,
            event: &event,
            capture: view,
            settlement: &settlement,
            projection,
        };
        let admission = EofProof {
            evidence,
            observation: &observation,
            candidate: &candidate,
        };
        let eof = hf_storage::EofResultPublication {
            usage: &candidate.usage,
            truncated: candidate.truncated,
            admission: &admission,
        };
        self.entry
            .writer()
            .finish_eof_result(&publication, &eof, io::deadline())?;
        self.task = Some(task);
        self.stream
            .claude_mut()
            .ok_or(Error::Refused)?
            .commit_eof_result(candidate)
    }
}
struct EofProof<'a> {
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    candidate: &'a EofResultCandidate,
}
impl EofResultAdmission for EofProof<'_> {
    fn admit(
        &self,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        usage: EofResultUsage<'_>,
    ) -> Result<(), InvalidIntent> {
        let expected = &self.candidate.usage;
        if evidence != self.evidence
            || observation != self.observation
            || observation.result.as_ref() != Some(&self.candidate.result)
            || self.candidate.start >= self.candidate.result.source_end
            || self.candidate.result.source_end - self.candidate.start
                > hf_interfaces::claude_ndjson::STRICT_WIRE_LINE_LIMIT as u64
            || usage.kind != expected.kind
            || usage.seq != expected.seq
            || usage.body != expected.body
            || usage.raw_len != expected.raw_len
            || usage.truncated != self.candidate.truncated
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}
