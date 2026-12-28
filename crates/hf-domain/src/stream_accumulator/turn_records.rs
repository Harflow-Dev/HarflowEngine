//! Live-turn facts from HarflowMCP backends/vibe.py.
use super::StreamAccumulator;
use crate::stream_observation::{FailureDiagnostic, StreamRecord};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    pub refusal: Option<String>,
    pub limit: Option<TurnLimit>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnLimit {
    pub turn_cap: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnRecord {
    Started,
    Answered(String),
    Refused { warning: String },
    LimitReached { notice: String, turn_cap: bool },
    QuotaConfirmed(FailureDiagnostic),
}

impl StreamAccumulator {
    pub(super) fn apply_turn(&mut self, record: TurnRecord) {
        match record {
            TurnRecord::Started => {
                self.withdraw_answer();
                self.is_error = None;
                self.notices.clear();
                self.denials.clear();
                self.turn = TurnFacts::default();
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
