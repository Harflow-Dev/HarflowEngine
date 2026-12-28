//! Turn facts from HarflowMCP backends/{vibe,antigravity}.py.
use super::StreamAccumulator;
use crate::stream_observation::{FailureDiagnostic, StreamRecord, TerminalResult, Usage};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    pub refusal: Option<String>,
    pub limit: Option<TurnLimit>,
    pub stopped_at_turn_limit: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnLimit {
    pub turn_cap: bool,
}

/// Cumulative process totals from HarflowMCP backends/antigravity.py.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedTurn {
    pub terminal: TerminalResult,
    pub answer: Option<String>,
    pub num_turns: Option<u64>,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnRecord {
    Started,
    Finished(FinishedTurn),
    Answered(String),
    Refused { warning: String },
    LimitReached { notice: String, turn_cap: bool },
    StoppedAtTurnLimit,
    QuotaConfirmed(FailureDiagnostic),
}

impl StreamAccumulator {
    pub(super) fn apply_turn(&mut self, record: TurnRecord) {
        match record {
            TurnRecord::Finished(turn) => self.finish_turn(turn),
            TurnRecord::Started => {
                self.withdraw_answer();
                self.is_error = None;
                self.notices.clear();
                self.denials.clear();
                // The process-wide stderr stop can arrive before a stdout turn marker.
                self.turn = TurnFacts {
                    stopped_at_turn_limit: self.turn.stopped_at_turn_limit,
                    ..TurnFacts::default()
                };
            }
            TurnRecord::Answered(text) => {
                if self.turn.limit.is_none() {
                    self.clear_refusal();
                    self.summary = Some(text);
                    self.saw_final_message = true;
                }
            }
            TurnRecord::Refused { warning } => {
                self.withdraw_answer();
                self.clear_refusal();
                if self.notices.len() >= super::NOTICE_MAX {
                    self.notices.pop();
                }
                self.notices.push(warning.clone());
                self.turn.refusal = Some(warning);
            }
            TurnRecord::LimitReached { notice, turn_cap } => {
                self.withdraw_answer();
                self.apply(StreamRecord::Notice(notice));
                self.turn.limit = Some(TurnLimit { turn_cap });
            }
            TurnRecord::StoppedAtTurnLimit => self.turn.stopped_at_turn_limit = true,
            TurnRecord::QuotaConfirmed(diagnostic) => {
                if self
                    .failure_diagnostic
                    .as_ref()
                    .is_none_or(|d| d.category == "provider_error")
                {
                    self.failure_diagnostic = Some(diagnostic);
                    self.error_result_seen = true;
                }
            }
        }
    }

    fn finish_turn(&mut self, turn: FinishedTurn) {
        self.result_count = self.result_count.saturating_add(1);
        self.turn_open = false;
        self.saw_final_message = true;
        if turn.terminal.is_error {
            self.is_error = Some(true);
            self.error_result_seen = true;
        }
        self.latest_result = Some(turn.terminal.clone());
        self.terminal = Some(turn.terminal);
        if let Some(answer) = turn.answer.filter(|text| !text.is_empty()) {
            self.summary = Some(answer);
        }
        if turn.num_turns.is_some() {
            self.num_turns = turn.num_turns;
        }
        if turn.usage.is_some() {
            self.usage = turn.usage;
        }
    }

    fn withdraw_answer(&mut self) {
        self.summary = None;
        self.saw_final_message = false;
    }

    fn clear_refusal(&mut self) {
        if let Some(warning) = self.turn.refusal.take()
            && let Some(index) = self.notices.iter().position(|notice| *notice == warning)
        {
            self.notices.remove(index);
        }
    }
}
