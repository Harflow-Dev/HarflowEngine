//! Canonical denial display requires the exact acknowledged ordinary result witness.
use super::ResultDenialReport;
use hf_application::task_runtime::{
    InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator,
};
use hf_domain::{
    process::ProcessExit,
    task_lifecycle::{ExecutionObservation, LifecycleEvidence, ResultWitness},
};
pub struct CanonicalTerminalDenialProjection<'a> {
    pub summary: Option<&'a str>,
    pub result: &'a ResultWitness,
    pub report: &'a ResultDenialReport,
    pub final_observation: &'a ExecutionObservation,
}
impl TerminalProjectionValidator for CanonicalTerminalDenialProjection<'_> {
    fn validate(
        &self,
        evidence: &LifecycleEvidence,
        facts: &TerminalProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        event_body: &[u8],
        seq: u64,
    ) -> Result<(), InvalidIntent> {
        let previous = &evidence.observation;
        let next = self.final_observation;
        if evidence.cancel.is_some()
            || previous.result.as_ref() != Some(self.result)
            || next.result.as_ref() != Some(self.result)
            || !self.result.success
            || self.result.turn != evidence.binding.attempt
            || self.result.source_end > previous.stdout_end
            || previous.capture_known_loss
            || previous.observation_gap
            || next.capture_known_loss
            || next.observation_gap
            || !next.drained
            || !next.input_closed
            || next.exit != ProcessExit::Code(0)
            || facts.exit_code != 0
            || facts.initial.status != "completed"
            || facts.initial.backend != "claude"
            || !facts.output_drained
        {
            return Err(InvalidIntent);
        }
        let mut reconstructed = previous.clone();
        reconstructed.exit = next.exit;
        reconstructed.drained = true;
        reconstructed.input_closed = true;
        if reconstructed != *next {
            return Err(InvalidIntent);
        }
        let (h, s) = super::terminal_projection_with_denials(facts, self.summary, self.report)?;
        if h != header
            || s != status
            || super::task_finished_with_denials(facts, seq, next, self.report)? != event_body
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}
