use super::{Error, codex_stream::CodexStream, stream::Stream};
use hf_domain::{
    ownership::Digest,
    task_lifecycle::{ExecutionObservation, ResultWitness},
};
use hf_interfaces::task_runtime::CapturedQuotaDiagnostic;
use hf_storage::EventAppend;

pub(super) type Diagnostic = (CapturedQuotaDiagnostic, Digest);

pub(super) enum AgentStream {
    Claude(Box<Stream>),
    Codex(Box<CodexStream>),
}
impl AgentStream {
    pub(super) fn claude(&self) -> Option<&Stream> {
        match self {
            Self::Claude(stream) => Some(stream),
            Self::Codex(_) => None,
        }
    }

    pub(super) fn claude_mut(&mut self) -> Option<&mut Stream> {
        match self {
            Self::Claude(stream) => Some(stream),
            Self::Codex(_) => None,
        }
    }

    pub(super) fn background(&self) -> bool {
        self.claude()
            .is_some_and(|stream| stream.background.is_some())
    }

    pub(super) fn consume(
        &mut self,
        bytes: &[u8],
        observation: &mut ExecutionObservation,
    ) -> Result<Vec<EventAppend>, Error> {
        match self {
            Self::Claude(stream) => stream.consume(bytes, observation),
            Self::Codex(stream) => stream.consume(bytes, observation),
        }
    }

    pub(super) fn close_input(&self) -> bool {
        self.claude().is_some_and(Stream::close_input)
    }

    pub(super) fn finish(&mut self) {
        match self {
            Self::Claude(stream) => {
                stream.finish();
            }
            Self::Codex(stream) => stream.finish(),
        }
    }

    pub(super) fn malformed(&self) -> bool {
        match self {
            Self::Claude(stream) => stream.malformed(),
            Self::Codex(stream) => stream.malformed(),
        }
    }

    pub(super) fn summary(&self) -> Option<(&str, &ResultWitness)> {
        match self {
            Self::Claude(stream) => stream.summary(),
            Self::Codex(stream) => stream.summary(),
        }
    }

    pub(super) fn next_seq(&self) -> u64 {
        match self {
            Self::Claude(stream) => stream.next_seq(),
            Self::Codex(stream) => stream.next_seq,
        }
    }

    pub(super) fn set_next_seq(&mut self, seq: u64) {
        match self {
            Self::Claude(stream) => stream.next_seq = seq,
            Self::Codex(stream) => stream.next_seq = seq,
        }
    }

    pub(super) fn take_diagnostic(&mut self) -> Option<Diagnostic> {
        match self {
            Self::Claude(stream) => stream
                .pending_diagnostic
                .take()
                .zip(stream.pending_quota_digest.take()),
            Self::Codex(stream) => stream.diagnostic.take(),
        }
    }
}
