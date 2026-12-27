//! Exec terminal records. Evidence: HarflowMCP 3ce4b9d backends/codex.py:1120-1149.
use super::StreamAccumulator;
use crate::stream_observation::{ResultClass, TerminalResult, Usage};

impl StreamAccumulator {
    pub(super) fn turn_completed(&mut self, usage: Option<Usage>) {
        self.num_turns = Some(self.num_turns.unwrap_or(0).saturating_add(1));
        if usage.is_some() {
            self.usage = usage;
        }
        self.terminal = Some(TerminalResult {
            subtype: "turn.completed".to_owned(),
            is_error: false,
            class: ResultClass::Success,
        });
    }

    pub(super) fn run_failed(&mut self, subtype: String) {
        self.is_error = Some(true);
        self.provisional_error(subtype);
    }

    pub(super) fn provisional_error(&mut self, subtype: String) {
        self.terminal = Some(TerminalResult {
            subtype: subtype.chars().take(100).collect(),
            is_error: true,
            class: ResultClass::Error,
        });
    }
}
