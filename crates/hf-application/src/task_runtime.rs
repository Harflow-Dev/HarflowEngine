//! Trusted canonical admission ports for private intent and first public projection.
use crate::task_lifecycle::InitialProjectionFacts;
use hf_domain::{
    ownership::PreparedRequest,
    process::ProcessIdentity,
    task_runtime::{LaunchIntent, LaunchIntentCreate},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidIntent;
pub trait InitialIntentValidator {
    fn backend(&self, intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent>;

    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent>;
}
pub struct SpawnProjectionFacts<'a> {
    pub initial: InitialProjectionFacts<'a>,
    pub child: &'a ProcessIdentity,
}
/// Canonical bridge event for the stored initial live-input intent.
pub struct InitialUserMessage {
    pub body: Vec<u8>,
    pub truncated: bool,
}
pub trait SpawnProjectionValidator {
    /// Optional trusted projection after the canonical Spawn validation succeeds.
    fn initial_user_message(
        &self,
        _intent: &LaunchIntent,
        _facts: &SpawnProjectionFacts<'_>,
    ) -> Result<Option<InitialUserMessage>, InvalidIntent> {
        Ok(None)
    }

    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent>;
}
/// Trusted writer-held capability checks actual child, live control and raw-source readiness.
/// Admission must be bounded/read-only and must not acquire storage or filesystem locks.
pub trait AcceptanceAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        readiness: &hf_domain::task_runtime::AcceptanceReadiness,
    ) -> Result<(), InvalidIntent>;
}
pub struct TerminalProjectionFacts<'a> {
    pub initial: InitialProjectionFacts<'a>,
    pub exit_code: i64,
    pub finished_at: &'a str,
    pub output_drained: bool,
    /// The task's stored launch-intent metadata; `None` is the legacy unrestricted launch.
    pub launch_metadata: Option<&'a [u8]>,
}
pub trait TerminalProjectionValidator {
    fn validate(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        facts: &TerminalProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        event_body: &[u8],
        event_seq: u64,
    ) -> Result<(), InvalidIntent>;
}
/// Original-owner proof of wait, actual EOF, reader join/FIFO and input reconciliation.
/// No caller-supplied Boolean or result record is sufficient to implement this capability.
pub trait TerminalAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        observation: &hf_domain::task_lifecycle::ExecutionObservation,
    ) -> Result<(), InvalidIntent>;
}
/// Strict production preparation decoder for deny-only root participant inventory.
/// Unknown/corrupt/legacy preparation must refuse rather than imply no agent.
pub trait RuntimeParticipantDecoder {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<ProcessIdentity>, InvalidIntent>;
}
/// Positive original-owner proof that no agent started and no uncertain probe remains.
pub trait PreAgentRefusalAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        reason: &str,
    ) -> Result<(), InvalidIntent>;
}

/// Writer-held positive declaration and exact settled incidental-stop evidence.
/// Implementations are bounded and perform no I/O inside storage transactions.
pub trait IncidentalStopAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        observation: &hf_domain::task_lifecycle::ExecutionObservation,
    ) -> Result<(), InvalidIntent>;
}

/// Writer-held positive proof of natural success with no failed background obligations.
/// Implementations are bounded and perform no I/O inside storage transactions.
pub trait NaturalResultAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        observation: &hf_domain::task_lifecycle::ExecutionObservation,
    ) -> Result<(), InvalidIntent>;
}

/// Original-writer proof of one canonical usage event and an exact successful EOF witness.
/// Implementations perform bounded validation without I/O or storage access.
pub trait EofResultAdmission {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        observation: &hf_domain::task_lifecycle::ExecutionObservation,
        usage: EofResultUsage<'_>,
    ) -> Result<(), InvalidIntent>;
}
/// Plain event values supplied independently by the storage transaction.
pub struct EofResultUsage<'a> {
    pub kind: &'a str,
    pub seq: u64,
    pub body: &'a [u8],
    pub raw_len: u64,
    pub truncated: bool,
}
