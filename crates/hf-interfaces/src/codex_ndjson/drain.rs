//! Bounded framing and projection of Codex stdout, and the facts of its stderr lines.
use super::{
    CodexStreamDecoder, Projected,
    denials::{MAX_DENIALS, refused_escalation},
};
use crate::stream_line::STREAM_LINE_LIMIT;
use hf_application::backend_stream::StreamDecoder;
use hf_domain::stream_observation::{StreamAccumulator, StreamRecord};
use serde_json::Value;
use std::ops::Range;

#[derive(Default)]
pub struct CodexDrain {
    decoder: CodexStreamDecoder,
    facts: StreamAccumulator,
    line: Vec<u8>,
    discarding: bool,
    pending_nonblank: bool,
    start: u64,
    offset: u64,
    fault: Option<Range<u64>>,
}

#[derive(Debug)]
pub struct DrainedLine {
    pub range: Range<u64>,
    pub bytes: Vec<u8>,
    pub events: Vec<Value>,
    pub omitted: usize,
    pub diagnostic: bool,
}

impl CodexDrain {
    /// Consumes at most one line before a fault. The caller loops over the remaining input.
    pub fn feed(&mut self, bytes: &[u8]) -> (usize, Option<DrainedLine>) {
        if self.fault.is_some() {
            self.offset += bytes.len() as u64;
            return (bytes.len(), None);
        }

        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let content_len = newline.unwrap_or(bytes.len());
        let consumed = content_len + usize::from(newline.is_some());
        self.offset += consumed as u64;

        self.pending_nonblank |= bytes[..content_len]
            .iter()
            .any(|&b| !b.is_ascii() || !hf_domain::text::py_is_whitespace(char::from(b)));
        if !self.discarding {
            if content_len > STREAM_LINE_LIMIT - self.line.len() {
                self.line = Vec::new();
                self.discarding = true;
            } else {
                self.line.extend_from_slice(&bytes[..consumed]);
            }
        }
        (consumed, newline.and_then(|_| self.complete_line(true)))
    }

    /// Returns the pending unterminated line, if any.
    pub fn finish(&mut self) -> Option<DrainedLine> {
        if self.start == self.offset || self.fault.is_some() {
            return None;
        }
        self.complete_line(false)
    }

    /// Observes one decoded stderr line, whose length the caller bounds, and reports whether it set the diagnostic.
    pub fn feed_stderr_line(&mut self, line: &str) -> bool {
        if self.facts.denials.len() < MAX_DENIALS
            && let Some(denial) = refused_escalation(line)
        {
            self.facts.denials.push(denial);
        }

        let had_diagnostic = self.facts.failure_diagnostic.is_some();
        if let Some(diagnostic) = self.decoder.stderr_line(line) {
            self.facts.apply(StreamRecord::Diagnostic(diagnostic));
        }
        !had_diagnostic && self.facts.failure_diagnostic.is_some()
    }

    pub fn facts(&self) -> &StreamAccumulator {
        &self.facts
    }

    pub fn fault(&self) -> Option<Range<u64>> {
        self.fault.clone()
    }

    pub fn pending_nonblank(&self) -> bool {
        self.pending_nonblank
    }

    fn complete_line(&mut self, terminated: bool) -> Option<DrainedLine> {
        let range = self.start..self.offset;
        self.start = self.offset;
        self.pending_nonblank = false;
        let bytes = std::mem::take(&mut self.line);
        let had_diagnostic = self.facts.failure_diagnostic.is_some();
        let Projected { events, omitted } = if std::mem::take(&mut self.discarding) {
            self.facts.apply(StreamRecord::Unparsable);
            Projected::default()
        } else {
            let content = &bytes[..bytes.len() - usize::from(terminated)];
            let Ok(mut decoded) = self.decoder.decode(content) else {
                self.fault = Some(range);
                return None;
            };
            for record in std::mem::take(&mut decoded.stream) {
                self.facts.apply(record);
            }
            let projected = self.decoder.project(&decoded, &self.facts);
            self.decoder.commit();
            projected
        };
        Some(DrainedLine {
            range,
            bytes,
            events,
            omitted,
            diagnostic: !had_diagnostic && self.facts.failure_diagnostic.is_some(),
        })
    }
}
