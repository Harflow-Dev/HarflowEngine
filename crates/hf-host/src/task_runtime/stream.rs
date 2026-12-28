//! Backend observations consume only positively committed original raw bytes.
//!
//! A line is validated completely before it changes the observation. Malformed output
//! never poisons the writer: the stream stops decoding, records a gap and keeps accepting
//! raw bytes; a result accepted on an earlier line stands.
use super::Error;
use hf_domain::{
    task_lifecycle::{ExecutionObservation, ResultWitness},
    task_runtime::ProductionInvitation,
};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome};
/// Why a line was not accepted.
pub(super) enum Fault {
    /// The agent's output broke the stream contract.
    Malformed,
    /// A local failure unrelated to the agent's output; it still poisons the writer.
    Internal(Error),
}
impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        Self::Internal(error)
    }
}
/// Result facts of the current line, committed only after the whole line is valid.
#[derive(Default)]
pub(super) struct Staged {
    pub(super) result: Option<ResultWitness>,
    pub(super) summary: Option<(String, ResultWitness)>,
    pub(super) terminal: bool,
    pub(super) denials: Option<(
        hf_interfaces::task_runtime::ResultDenialReport,
        ResultWitness,
    )>,
    pub(super) turn_cap: Option<hf_interfaces::task_runtime::CapturedTurnCap>,
    pub(super) version: Option<String>,
}
pub struct Stream {
    pub(super) decoder: Decoder,
    pub(super) pending_quota_digest: Option<hf_domain::ownership::Digest>,
    pub(super) turn_cap: Option<hf_interfaces::task_runtime::CapturedTurnCap>,
    pub(super) pending_diagnostic: Option<hf_interfaces::task_runtime::CapturedQuotaDiagnostic>,
    pub(super) stop: Option<super::stream_stop::PendingStop>,
    pub(super) background: Option<super::stream_background::BackgroundState>,
    pub(super) session: String,
    pub(super) attempt: hf_domain::ownership::Id,
    pub(super) initialized: bool,
    pub(super) terminal: bool,
    pub(super) tools: Vec<(Option<String>, String)>,
    pub(super) seen: Vec<(Option<String>, String)>,
    pub(super) offset: u64,
    pub(super) provenance: Option<hf_domain::ownership::Digest>,
    pub(super) line: Vec<u8>,
    pub(super) task: hf_domain::task_read::TaskId,
    pub(super) next_seq: u64,
    pub(super) turn_open: bool,
    pub(super) blocks: Vec<u64>,
    pub(super) summary: Option<(String, ResultWitness)>,
    pub(super) denials: Option<(
        hf_interfaces::task_runtime::ResultDenialReport,
        ResultWitness,
    )>,
    pub(super) version: Option<String>,
    malformed: bool,
    pub(super) quota_error_seen: bool,
    pub(super) staged: Staged,
}
impl Stream {
    pub fn new(v: &ProductionInvitation) -> Result<Self, Error> {
        Self::initialize(v, false)
    }
    #[cfg(test)]
    pub fn new_background_for_test(v: &ProductionInvitation) -> Result<Self, Error> {
        Self::initialize(v, true)
    }
    pub(super) fn new_admitted(v: &ProductionInvitation, background: bool) -> Result<Self, Error> {
        Self::initialize(v, background)
    }
    fn initialize(v: &ProductionInvitation, background: bool) -> Result<Self, Error> {
        let session = v.session.as_ref().ok_or(Error::Refused)?.as_str();
        let decoder = if background {
            Decoder::new_production_background(
                v.binding.attempt.clone(),
                Limits::default(),
                session,
            )
        } else {
            Decoder::new_production(v.binding.attempt.clone(), Limits::default())
        }
        .map_err(|_| Error::Refused)?;
        Ok(Self {
            decoder,
            turn_cap: None,
            pending_diagnostic: None,
            pending_quota_digest: None,
            stop: None,
            background: background.then(Default::default),
            session: session.into(),
            attempt: v.binding.attempt.clone(),
            initialized: false,
            terminal: false,
            tools: Vec::new(),
            seen: Vec::new(),
            offset: 0,
            provenance: None,
            line: Vec::new(),
            task: v.binding.task.clone(),
            next_seq: 1,
            turn_open: false,
            blocks: Vec::new(),
            summary: None,
            denials: None,
            version: None,
            malformed: false,
            quota_error_seen: false,
            staged: Staged::default(),
        })
    }
    /// Malformed output returns the events of earlier lines and marks the stream; only a
    /// local failure is an error.
    pub fn consume(
        &mut self,
        bytes: &[u8],
        observation: &mut ExecutionObservation,
    ) -> Result<Vec<hf_storage::EventAppend>, Error> {
        #[cfg(test)]
        super::seams::stream_hook(self);
        let result = self.consume_batch(bytes, observation);
        #[cfg(test)]
        super::seams::stream_hook(self);
        result
    }
    fn consume_batch(
        &mut self,
        bytes: &[u8],
        observation: &mut ExecutionObservation,
    ) -> Result<Vec<hf_storage::EventAppend>, Error> {
        self.pending_diagnostic = None;
        self.pending_quota_digest = None;
        let mut events = Vec::new();
        if self.background.is_some() && observation.observation_gap {
            self.malformed = true;
        }
        if self.malformed {
            return Ok(events);
        }
        match self.feed_all(bytes, observation, &mut events) {
            Ok(()) => Ok(events),
            Err(Fault::Malformed) => {
                self.malformed = true;
                self.staged = Staged::default();
                self.line.clear();
                observation.observation_gap = true;
                Ok(events)
            }
            Err(Fault::Internal(error)) => Err(error),
        }
    }
    fn feed_all(
        &mut self,
        bytes: &[u8],
        observation: &mut ExecutionObservation,
        events: &mut Vec<hf_storage::EventAppend>,
    ) -> Result<(), Fault> {
        let mut retention_full = false;
        let mut at = 0;
        while at < bytes.len() {
            let feed = self.decoder.feed(&bytes[at..]);
            if feed.consumed == 0 {
                return Err(Fault::Malformed);
            }
            self.line.extend_from_slice(&bytes[at..at + feed.consumed]);
            if self.line.len() > hf_interfaces::claude_ndjson::STRICT_WIRE_LINE_LIMIT {
                return Err(Fault::Malformed);
            }
            at += feed.consumed;
            self.offset += feed.consumed as u64;
            let provenance =
                if self.background.is_some() && !matches!(&feed.outcome, Outcome::NeedMore) {
                    Some(self.line_provenance())
                } else {
                    None
                };
            self.line_outcome(feed.outcome, observation, events, &mut retention_full)?;
            if self.line.is_empty() && provenance.is_some() {
                self.provenance = provenance;
            }
        }
        Ok(())
    }
    fn line_outcome(
        &mut self,
        outcome: Outcome,
        observation: &mut ExecutionObservation,
        events: &mut Vec<hf_storage::EventAppend>,
        retention_full: &mut bool,
    ) -> Result<(), Fault> {
        match outcome {
            Outcome::QuotaError {
                diagnostic,
                session,
            } => {
                self.quota_error(diagnostic, session)?;
            }
            Outcome::Event(records) => {
                self.line_records(records, observation, events, retention_full)?;
            }
            Outcome::StopResponse(request) => {
                if !self.initialized {
                    return Err(Fault::Malformed);
                }
                let start = self.offset.saturating_sub(self.line.len() as u64);
                self.stop
                    .as_mut()
                    .ok_or(Fault::Malformed)?
                    .acknowledge(&request, start)?;
                self.line.clear();
            }
            Outcome::Background(frame) => {
                if !self.initialized {
                    return Err(Fault::Malformed);
                }
                if let Some(stop) = &mut self.stop {
                    let start = self.offset.saturating_sub(self.line.len() as u64);
                    stop.observe(&frame, start)?;
                }
                self.background
                    .as_mut()
                    .ok_or(Fault::Malformed)?
                    .observe(frame)?;
                if let Some(stop) = &mut self.stop {
                    stop.invalid |= self
                        .background
                        .as_ref()
                        .is_none_or(|b| !b.stop_bindings_valid());
                }
                self.line.clear();
            }
            Outcome::BackgroundInventory => {
                if !self.initialized || self.background.is_none() {
                    return Err(Fault::Malformed);
                }
                self.line.clear();
            }
            Outcome::NeedMore => (),
            _ => return Err(Fault::Malformed),
        }
        Ok(())
    }
    fn line_provenance(&self) -> hf_domain::ownership::Digest {
        use hf_application::owner_runtime::DigestPort;
        let previous = self.provenance.as_ref().map_or("", |d| d.as_str());
        hf_storage::Sha256Digest.digest_parts(&[
            b"incidental-stdout-chain-v1",
            &(previous.len() as u64).to_be_bytes(),
            previous.as_bytes(),
            &(self.line.len() as u64).to_be_bytes(),
            &self.line,
        ])
    }
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }
    /// The successful root summary; never present once the stream is malformed.
    pub fn summary(&self) -> Option<(&str, &ResultWitness)> {
        if self.malformed || self.background.is_some() {
            return None;
        }
        self.summary
            .as_ref()
            .map(|(text, result)| (text.as_str(), result))
    }
    /// Publishes the staged facts of a fully valid line.
    pub(super) fn commit(&mut self, observation: &mut ExecutionObservation) {
        let staged = std::mem::take(&mut self.staged);
        if let Some(background) = &mut self.background {
            if let Some(result) = staged.result {
                // Validation occurred before event publication in line_records.
                background.result(result, staged.summary.map(|(text, _)| text));
            }
            return;
        }
        if staged.version.is_some() {
            self.version = staged.version;
        }
        if staged.denials.is_some() {
            self.denials = staged.denials;
        }
        if staged.turn_cap.is_some() {
            self.turn_cap = staged.turn_cap;
        }
        self.terminal |= staged.terminal;
        if staged.result.is_some() {
            observation.result = staged.result;
        }
        if staged.summary.is_some() {
            self.summary = staged.summary;
        }
    }
    #[cfg(test)]
    pub fn provisional_result_for_test(&self) -> Option<(&ResultWitness, Option<&str>)> {
        if self.malformed {
            return None;
        }
        self.background.as_ref()?.provisional()
    }
    pub(super) fn idle_candidate(
        &self,
        stdout_end: u64,
        stderr_end: u64,
    ) -> Option<hf_domain::task_runtime::IdleCandidate> {
        if self.malformed
            || !self.initialized
            || !self.line.is_empty()
            || !self.tools.is_empty()
            || self.turn_open
            || !self.blocks.is_empty()
            || self.offset != stdout_end
        {
            return None;
        }
        let (result, open_tasks) = self.background.as_ref()?.idle_result()?;
        Some(hf_domain::task_runtime::IdleCandidate {
            stdout_end,
            stderr_end,
            result,
            open_tasks,
        })
    }
    /// Closing the agent's input follows a completed turn or any malformed output.
    pub fn close_input(&self) -> bool {
        self.malformed
            || self.quota_error_seen
            || (self.terminal && self.tools.is_empty() && !self.turn_open && self.blocks.is_empty())
    }
    pub fn malformed(&self) -> bool {
        self.malformed
    }
    /// Consumes only an ordinary initialized blank tail at its proved stdout endpoint.
    pub(super) fn finish_blank_tail(&mut self, stdout_end: u64) -> bool {
        if self.background.is_some()
            || !self.initialized
            || self.malformed
            || self.offset != stdout_end
            || !self.decoder.finish_blank_tail(&self.line)
        {
            return false;
        }
        self.line.clear();
        true
    }
    /// A partial last line at exit counts as malformed. Returns whether the stream is
    /// malformed.
    pub fn finish(&mut self) -> bool {
        if !self.malformed && self.decoder.finish().is_err() {
            self.malformed = true;
        }
        self.malformed
    }
}
