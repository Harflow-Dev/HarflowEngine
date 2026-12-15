//! Immutable ordinary result selection from exact unterminated stdout bytes.
use super::{Error, stream::Stream};
use hf_application::owner_runtime::DigestPort;
use hf_domain::task_lifecycle::ResultWitness;

pub(super) struct EofResultCandidate {
    pub(super) result: ResultWitness,
    pub(super) summary: Option<String>,
    pub(super) usage: hf_storage::EventAppend,
    pub(super) truncated: bool,
    pub(super) start: u64,
}
impl Stream {
    pub(super) fn peek_eof_result(&self, stdout_end: u64, at: &str) -> Option<EofResultCandidate> {
        if self.background.is_some()
            || !self.initialized
            || self.malformed()
            || self.terminal
            || self.quota_error_seen
            || !self.tools.is_empty()
            || self.turn_open
            || !self.blocks.is_empty()
            || self.offset != stdout_end
            || self.line.is_empty()
            || self.staged.result.is_some()
        {
            return None;
        }
        let records = self.decoder.peek_eof_result(&self.line)?;
        if records[0].cli_session != self.session || records[0].attempt != self.attempt {
            return None;
        }
        let start = stdout_end.checked_sub(self.line.len() as u64)?;
        if start >= stdout_end {
            return None;
        }
        let result = ResultWitness {
            turn: self.attempt.clone(),
            digest: hf_storage::Sha256Digest.digest_parts(&[&self.line]),
            source_end: stdout_end,
            success: true,
        };
        let mut events = hf_interfaces::task_runtime::backend_events(
            &self.line,
            &self.task,
            self.next_seq,
            at,
            start,
        )
        .ok()?;
        if events.len() != 1 {
            return None;
        }
        let event = events.pop()?;
        if event.kind != "usage" {
            return None;
        }
        Some(EofResultCandidate {
            summary: hf_interfaces::task_runtime::successful_result_summary(&self.line).ok()?,
            result,
            usage: hf_storage::EventAppend {
                seq: self.next_seq,
                kind: event.kind,
                raw_len: event.body.len() as u64,
                body: event.body,
            },
            truncated: event.truncated,
            start,
        })
    }
    pub(super) fn commit_eof_result(&mut self, candidate: EofResultCandidate) -> Result<(), Error> {
        if !self.decoder.close_eof_result(&self.line) {
            return Err(Error::Refused);
        }
        self.line.clear();
        self.terminal = true;
        self.next_seq = candidate.usage.seq.checked_add(1).ok_or(Error::Refused)?;
        self.summary = candidate.summary.map(|text| (text, candidate.result));
        Ok(())
    }
}
