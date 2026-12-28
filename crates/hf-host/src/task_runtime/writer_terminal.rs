//! Canonical ordinary terminal document selection and publication.
use super::writer_finish::{
    OwnerAttestation, TerminalMode, exit_code, final_summary, terminal_event,
};
use super::{Error, task_projection, writer_service::Runtime};
use hf_domain::{
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    task_runtime::*,
};
use hf_interfaces::task_runtime::*;
use hf_platform::task_runtime::raw::SyncedCaptureView;
use hf_storage::TerminalPublication;
impl Runtime {
    pub(super) fn publish_final(
        &mut self,
        proof: &SettlementAttestation,
        at: &str,
        view: &SyncedCaptureView,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
    ) -> Result<bool, Error> {
        let backend = self.entry.writer().admission.backend();
        let code = exit_code(proof.exit)?;
        let diagnostic = self.final_diagnostic(evidence, observation, mode);
        let turn_cap = self.final_turn_cap(evidence, observation, mode);
        let status = self.selected_status(
            diagnostic.as_ref(),
            turn_cap.as_ref(),
            observation,
            evidence.cancel.is_some(),
            code,
        )?;
        let turn_cap = turn_cap.filter(|_| status == "timed_out");
        let denial_bundle = self
            .final_denials(evidence, observation, mode, status, diagnostic.is_some())
            .cloned();
        let denials = denial_bundle.as_ref();
        let declaration =
            (mode != TerminalMode::Ordinary).then_some(self.entry.writer().admission.clone());
        let mut task = self.task.as_ref().ok_or(Error::Refused)?.clone();
        let summary = final_summary(&self.stream, observation, evidence, status, mode);
        task_projection::finish(
            &mut task,
            match &turn_cap {
                Some(cap) => task_projection::FinishProjection::TurnCap(cap.clone()),
                None => task_projection::FinishProjection::Ordinary(status.into()),
            },
            code,
            at,
            summary.map(|(text, _)| text),
            evidence.cancel.as_ref(),
            &self.intent.metadata,
        )?;
        apply_disclosure(
            &mut task,
            code,
            at,
            &self.intent.metadata,
            (summary.map(|(text, _)| text), denials.map(|(r, _)| r)),
            diagnostic.as_ref(),
        )?;
        let facts = task_projection::terminal_facts(&task, code, at, &self.intent.metadata);
        let event = finished_event(
            &facts,
            self.stream.next_seq(),
            observation,
            denials.map(|(r, _)| r),
        )?;
        let admission = owner_attestation(self, proof, evidence, observation, declaration);
        let summary_projection =
            summary.map(|(summary, result)| CanonicalTerminalSummaryProjection { summary, result });
        let quota_projection = super::terminal_diagnostic::quota_projection(
            backend,
            diagnostic.as_ref(),
            evidence,
            observation,
            proof,
        );
        let denial_projection =
            denial_validator(denials, summary.map(|(text, _)| text), observation);
        let turn_cap_projection =
            super::terminal_turn_cap::projection(turn_cap.as_ref(), evidence, observation, proof);
        let projection = projection_validator(
            quota_projection.as_ref(),
            turn_cap_projection.as_ref(),
            denial_projection.as_ref(),
            summary_projection.as_ref(),
        );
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
    fn final_denials(
        &self,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
        status: &str,
        diagnostic: bool,
    ) -> Option<&(ResultDenialReport, hf_domain::task_lifecycle::ResultWitness)> {
        self.stream
            .claude()?
            .denials
            .as_ref()
            .filter(|(_, result)| {
                mode == TerminalMode::Ordinary
                    && !diagnostic
                    && status == "completed"
                    && evidence.cancel.is_none()
                    && !self.stream.background()
                    && super::terminal_diagnostic::clean_diagnostic_observation(
                        &evidence.observation,
                        observation,
                    )
                    && evidence.observation.result.as_ref() == Some(result)
                    && observation.result.as_ref() == Some(result)
                    && result.success
            })
    }
}

fn denial_validator<'a>(
    denials: Option<&'a (ResultDenialReport, hf_domain::task_lifecycle::ResultWitness)>,
    summary: Option<&'a str>,
    observation: &'a ExecutionObservation,
) -> Option<CanonicalTerminalDenialProjection<'a>> {
    denials.map(|(report, result)| CanonicalTerminalDenialProjection {
        summary,
        result,
        report,
        final_observation: observation,
    })
}

fn projection_validator<'a>(
    quota: Option<&'a CanonicalQuotaTerminalProjection<'_>>,
    turn_cap: Option<&'a CanonicalTurnCapTerminalProjection<'_>>,
    denial: Option<&'a CanonicalTerminalDenialProjection<'_>>,
    summary: Option<&'a CanonicalTerminalSummaryProjection<'_>>,
) -> &'a dyn hf_application::task_runtime::TerminalProjectionValidator {
    match (quota, turn_cap, denial, summary) {
        (Some(projection), _, _, _) => projection,
        (_, Some(projection), _, _) => projection,
        (_, _, Some(projection), _) => projection,
        (_, _, _, Some(projection)) => projection,
        _ => &CanonicalTerminalProjection,
    }
}
fn apply_disclosure(
    task: &mut hf_storage::TaskCreate,
    code: i64,
    at: &str,
    metadata: &[u8],
    display: (Option<&str>, Option<&ResultDenialReport>),
    diagnostic: Option<&CapturedQuotaDiagnostic>,
) -> Result<(), Error> {
    let facts = task_projection::terminal_facts(task, code, at, metadata);
    let (summary, report) = display;
    let projection = match (diagnostic, report) {
        (Some(d), _) => Some(terminal_projection_with_quota(&facts, d)),
        (_, Some(r)) => Some(terminal_projection_with_denials(&facts, summary, r)),
        _ => None,
    };
    if let Some(projection) = projection {
        let (header, status) = projection.map_err(|_| Error::Refused)?;
        task.header = header;
        task.status = status;
    }
    Ok(())
}

fn finished_event(
    facts: &hf_application::task_runtime::TerminalProjectionFacts<'_>,
    seq: u64,
    observation: &ExecutionObservation,
    report: Option<&ResultDenialReport>,
) -> Result<hf_storage::EventAppend, Error> {
    let mut event = terminal_event(facts, seq, observation)?;
    if let Some(report) = report {
        event.body = task_finished_with_denials(facts, seq, observation, report)
            .map_err(|_| Error::Refused)?;
        event.raw_len = event.body.len() as u64;
    }
    Ok(event)
}

fn owner_attestation<'a>(
    runtime: &Runtime,
    proof: &SettlementAttestation,
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    declaration: Option<super::idle_admission::Admission>,
) -> OwnerAttestation<'a> {
    OwnerAttestation {
        binding: evidence.binding.clone(),
        owner: runtime.entry.bootstrap().owner.clone(),
        previous: &evidence.observation,
        next: observation,
        revision: evidence.revision,
        child: proof.child.clone(),
        declaration,
    }
}
