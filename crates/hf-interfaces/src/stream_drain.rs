//! Bounded stream framing following HarflowMCP stream.py and tasks.py.
use crate::stream_line::{self, Line, STREAM_LINE_LIMIT};
use hf_application::backend_stream::LineFault;
use hf_domain::stream_observation::{StreamAccumulator, StreamRecord};
use serde_json::Value;
use std::ops::Range;

pub trait LineParser {
    fn event(
        &mut self,
        event: &Value,
        facts: &mut StreamAccumulator,
    ) -> Result<Projected, LineFault>;
    fn stderr(&mut self, line: &str, facts: &mut StreamAccumulator);
}

#[derive(Debug, Default)]
pub struct Projected {
    pub events: Vec<Value>,
    pub omitted: usize,
}

#[derive(Default)]
pub struct StreamDrain<P: LineParser> {
    parser: P,
    facts: StreamAccumulator,
    line: Vec<u8>,
    discarding: bool,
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

impl<P: LineParser> StreamDrain<P> {
    /// Consumes at most one line before a fault. The caller loops over the remaining input.
    pub fn feed(&mut self, bytes: &[u8]) -> (usize, Option<DrainedLine>) {
        if self.fault.is_some() {
            self.offset = self.offset.saturating_add(bytes.len() as u64);
            return (bytes.len(), None);
        }

        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let content_len = newline.unwrap_or(bytes.len());
        let consumed = content_len + usize::from(newline.is_some());
        self.offset = self.offset.saturating_add(consumed as u64);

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

    /// Observes one decoded stderr line and reports whether it changed the diagnostic. The caller drops blank and
    /// oversized lines: parsers may match consecutive lines.
    pub fn feed_stderr_line(&mut self, line: &str) -> bool {
        let previous = self.facts.failure_diagnostic.clone();
        self.parser.stderr(line, &mut self.facts);
        previous != self.facts.failure_diagnostic
    }

    pub fn facts(&self) -> &StreamAccumulator {
        &self.facts
    }

    pub fn fault(&self) -> Option<Range<u64>> {
        self.fault.clone()
    }

    fn complete_line(&mut self, terminated: bool) -> Option<DrainedLine> {
        let range = self.start..self.offset;
        self.start = self.offset;
        let bytes = std::mem::take(&mut self.line);
        let previous = self.facts.failure_diagnostic.clone();
        let Projected { events, omitted } = if std::mem::take(&mut self.discarding) {
            self.facts.apply(StreamRecord::Unparsable);
            Projected::default()
        } else {
            let content = &bytes[..bytes.len() - usize::from(terminated)];
            let projected = match stream_line::parse(content) {
                Line::Blank => Ok(Projected::default()),
                Line::Unparsable => {
                    self.facts.apply(StreamRecord::Unparsable);
                    Ok(Projected::default())
                }
                Line::Object(event) => self.parser.event(&event, &mut self.facts),
                Line::RejectedContainer => Err(LineFault::Malformed),
            };
            let Ok(projected) = projected else {
                self.fault = Some(range);
                self.facts.apply(StreamRecord::RunFailed {
                    subtype: "malformed_stream".into(),
                });
                return None;
            };
            projected
        };
        Some(DrainedLine {
            range,
            bytes,
            events,
            omitted,
            diagnostic: previous != self.facts.failure_diagnostic,
        })
    }
}
