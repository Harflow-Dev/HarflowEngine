//! Private commands require the qualified original owner/writer pipes.
use crate::{
    ownership::OwnerClaim,
    process::{ProcessExit, ProcessIdentity},
    task_lifecycle::LifecycleBinding,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterEnvelope {
    pub binding: LifecycleBinding,
    pub owner: OwnerClaim,
    pub writer: ProcessIdentity,
    pub revision: u64,
    pub ownership_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriterOperation {
    PollCancel,
    AbortStop {
        request_id: String,
        frame_digest: crate::ownership::Digest,
        registered_stdout_end: u64,
        registered_stderr_end: u64,
    },
    RegisterStop {
        candidate: super::IdleCandidate,
        task_id: String,
        request_id: String,
        frame_digest: crate::ownership::Digest,
        frame_len: u64,
    },
    ConfirmStop {
        request_id: String,
        frame_digest: crate::ownership::Digest,
        frame_len: u64,
        registered_stdout_end: u64,
    },
    CheckIdle {
        stdout_end: u64,
        stderr_end: u64,
    },
    ConfirmIdle(super::IdleCandidate),
    InputClosed {
        candidate: super::IdleCandidate,
        cause: super::InputCloseCause,
    },
    SurvivorEvidence(Vec<u8>),
    NotStarted {
        proof: ProbeAttestation,
        reason: String,
    },
    Spawn {
        child: ProcessIdentity,
        started_at: String,
    },
    Capture {
        stderr: bool,
        offset: u64,
        bytes: Vec<u8>,
    },
    Finish {
        proof: SettlementAttestation,
        finished_at: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriterOutcome {
    Plain,
    StopRegistered,
    StopWritten,
    StopAborted,
    StopIneligible,
    IdleEligible,
    IdleIneligible,
    InputCloseRecorded,
    NoRequest,
    Adopted,
    SurvivorSkipped,
}
impl WriterOperation {
    /// Exact lifecycle/ownership revision deltas for a legal acknowledgement.
    pub fn revision_delta(&self, outcome: WriterOutcome) -> Option<(u64, u64)> {
        match (self, outcome) {
            (Self::AbortStop { .. }, WriterOutcome::StopAborted) => Some((0, 0)),
            (Self::AbortStop { .. }, _) => None,
            (
                Self::RegisterStop { .. },
                WriterOutcome::StopRegistered | WriterOutcome::StopIneligible,
            )
            | (Self::ConfirmStop { .. }, WriterOutcome::StopWritten) => Some((0, 0)),
            (Self::RegisterStop { .. } | Self::ConfirmStop { .. }, _) => None,
            (
                Self::CheckIdle { .. } | Self::ConfirmIdle(_),
                WriterOutcome::IdleEligible | WriterOutcome::IdleIneligible,
            ) => Some((0, 0)),
            (Self::InputClosed { .. }, WriterOutcome::InputCloseRecorded) => Some((0, 0)),
            (Self::CheckIdle { .. } | Self::ConfirmIdle(_) | Self::InputClosed { .. }, _) => None,
            (Self::PollCancel, WriterOutcome::NoRequest) => Some((0, 0)),
            (Self::PollCancel, WriterOutcome::Adopted) => Some((1, 1)),
            (Self::PollCancel, WriterOutcome::Plain) => None,
            (Self::SurvivorEvidence(_), WriterOutcome::Plain | WriterOutcome::SurvivorSkipped) => {
                Some((0, 0))
            }
            (Self::Spawn { .. }, WriterOutcome::Plain) => Some((1, 1)),
            (_, WriterOutcome::Plain) => Some((1, 0)),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeAttestation {
    pub child: ProcessIdentity,
    pub exit: ProcessExit,
    pub backend_digest: crate::ownership::Digest,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotStarted {
    pub envelope: WriterEnvelope,
    pub reason: String,
    pub proof: ProbeAttestation,
}
/// Untrusted decoded facts until admitted on the original qualified owner channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettlementAttestation {
    pub child: ProcessIdentity,
    pub exit: ProcessExit,
    pub stdout_end: u64,
    pub stderr_end: u64,
    pub input_bytes: u64,
    pub source_binding: crate::ownership::Digest,
    /// Whether capture bytes were read but never delivered, and why.
    pub capture_loss: CaptureLoss,
}
/// Why capture bytes were read but never delivered. The wire carries it as the finish
/// opcode (2, 4, 5); the durable raw loss file carries it as one fixed line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureLoss {
    None,
    /// The queue stayed full for the stall bound.
    Stall,
    /// The reader's consumer disconnected.
    Disconnect,
}
impl CaptureLoss {
    pub fn is_loss(self) -> bool {
        self != Self::None
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterCommand {
    pub envelope: WriterEnvelope,
    pub operation: WriterOperation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterAcknowledgement {
    pub outcome: WriterOutcome,
    pub envelope: WriterEnvelope,
    pub stdout_end: u64,
    pub stderr_end: u64,
    pub close_input: bool,
    pub terminal: bool,
    pub source_binding: Option<crate::ownership::Digest>,
}
/// Positive launch acknowledgement, distinct from full-control AcceptanceRecorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Started {
    pub envelope: WriterEnvelope,
    pub child: ProcessIdentity,
    pub source_binding: crate::ownership::Digest,
}
