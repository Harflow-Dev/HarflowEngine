//! Drainable internal observations, without execution, correlation or acceptance authority.
mod background;
mod bounded;
mod denial_store;
mod denials;
pub(crate) use denials::result_only_unclassified;
#[cfg(test)]
#[path = "claude_ndjson/denials_tests.rs"]
mod denials_tests;
mod diagnostics;
pub use diagnostics::root_rate_limit_diagnostic;
mod evidence_store;
mod facts;
mod inert_metadata;
mod ingest;
mod inventory;
pub use inert_metadata::root_inert_metadata;
mod json;
mod limits;
mod normalize;
mod permission_frame;
mod production;
mod project;
mod stop;
mod strict_line;
pub use background::{BackgroundFrame, BackgroundKind, decode_background_frame};
pub use denials::{
    DenialEvidence, MEASURED_DENIAL_VERSIONS, categories, classify as classify_denials,
};
use hf_domain::{
    backend::{BackendError, BackendRecord},
    ownership::Id,
};
pub use ingest::{ClaudeStreamDecoder, Decoded};
pub use limits::{Limits, STRICT_WIRE_LINE_LIMIT};
use production::production_boundary;
pub use production::{Boundary, line_boundary};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    NeedMore,
    Event(Vec<BackendRecord>),
    QuotaError {
        diagnostic: hf_domain::stream_observation::FailureDiagnostic,
        session: Option<String>,
    },
    Background(BackgroundFrame),
    BackgroundInventory,
    StopResponse(String),
    Fault(BackendError),
    Closed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub consumed: usize,
    pub outcome: Outcome,
}
/// Retains only one bounded partial line. The caller retains unconsumed bytes.
pub struct Decoder {
    attempt: Id,
    limits: Limits,
    pending: Vec<u8>,
    fault: Option<BackendError>,
    closed: bool,
    production: bool,
    background_session: Option<String>,
}
impl Decoder {
    pub fn new(attempt: Id, limits: Limits) -> Result<Self, BackendError> {
        Ok(Self {
            attempt,
            limits: limits.validate()?,
            pending: Vec::new(),
            fault: None,
            closed: false,
            production: false,
            background_session: None,
        })
    }
    /// Production parsing preserves fixture refusals while admitting actual CLI metadata.
    pub fn new_production(attempt: Id, limits: Limits) -> Result<Self, BackendError> {
        let mut decoder = Self::new(attempt, limits)?;
        decoder.production = true;
        Ok(decoder)
    }
    /// Explicit internal mode; existing production callers remain one-shot.
    pub fn new_production_background(
        attempt: Id,
        limits: Limits,
        expected_session: &str,
    ) -> Result<Self, BackendError> {
        let mut decoder = Self::new_production(attempt, limits)?;
        if !normalize::valid_string(expected_session, limits) {
            return Err(BackendError::Session);
        }
        decoder.background_session = Some(expected_session.to_owned());
        Ok(decoder)
    }
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }
    pub fn feed(&mut self, input: &[u8]) -> Feed {
        if let Some(error) = self.fault {
            return Feed {
                consumed: 0,
                outcome: Outcome::Fault(error),
            };
        }
        if self.closed {
            return Feed {
                consumed: 0,
                outcome: Outcome::Closed,
            };
        }
        for (index, byte) in input.iter().take(4096).enumerate() {
            if *byte == b'\n' {
                let result = self.decode_line();
                self.pending.clear();
                return match result {
                    Ok(outcome) => Feed {
                        consumed: index + 1,
                        outcome,
                    },
                    Err(error) => self.fail(index + 1, error),
                };
            }
            if self.pending.len() == self.limits.max_line_bytes {
                return self.fail(index + 1, BackendError::Budget);
            }
            self.pending.push(*byte);
        }
        Feed {
            consumed: input.len().min(4096),
            outcome: Outcome::NeedMore,
        }
    }
    fn fail(&mut self, consumed: usize, error: BackendError) -> Feed {
        self.pending.clear();
        self.fault = Some(error);
        Feed {
            consumed,
            outcome: Outcome::Fault(error),
        }
    }
    /// Closes an ordinary production decoder on an attested blank final fragment.
    /// Refusal leaves the decoder unchanged; the caller owns EOF authority.
    pub fn finish_blank_tail(&mut self, expected: &[u8]) -> bool {
        if !self.production
            || self.background_session.is_some()
            || self.closed
            || self.fault.is_some()
            || self.pending.is_empty()
            || self.pending.len() > self.limits.max_line_bytes
            || self.pending != expected
            || !std::str::from_utf8(&self.pending).is_ok_and(hf_domain::text::py_is_blank)
        {
            return false;
        }
        self.pending.clear();
        self.closed = true;
        true
    }
    /// Immutable strict ordinary decoding of an exact final successful result fragment.
    pub fn peek_eof_result(&self, expected: &[u8]) -> Option<Vec<BackendRecord>> {
        if !self.production
            || self.background_session.is_some()
            || self.closed
            || self.fault.is_some()
            || self.pending.is_empty()
            || self.pending.len() > self.limits.max_line_bytes
            || self.pending != expected
        {
            return None;
        }
        let Outcome::Event(records) = self.decode_line().ok()? else {
            return None;
        };
        if records.len() != 1
            || records[0].parent.is_some()
            || records[0].kind != (hf_domain::backend::RecordKind::Terminal { failed: false })
        {
            return None;
        }
        Some(records)
    }
    /// Closes a previously admitted exact EOF fragment after confirmed publication.
    pub fn close_eof_result(&mut self, expected: &[u8]) -> bool {
        if self.peek_eof_result(expected).is_none() {
            return false;
        }
        self.pending.clear();
        self.closed = true;
        true
    }
    /// Clean physical EOF is permitted without a terminal observation.
    pub fn finish(&mut self) -> Result<(), BackendError> {
        if let Some(error) = self.fault {
            return Err(error);
        }
        if !self.pending.is_empty() {
            self.fail(0, BackendError::Truncated);
            return Err(BackendError::Truncated);
        }
        self.closed = true;
        Ok(())
    }
}
