//! Accumulates neutral stream records. Evidence: HarflowMCP 3ce4b9d backends/base.py `Accumulator`
//! and backends/claude.py `ingest`.
use crate::stream_observation::{
    Denial, FailureDiagnostic, JsonText, ObservedModel, ResultClass, ResultFacts, StreamRecord,
    TerminalResult, Usage,
};
use std::collections::{BTreeMap, BTreeSet};

mod exec_records;
pub(crate) mod turn_records;

const NOTICE_MAX: usize = 100;
const BACKGROUND_DETAILS_MAX: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamAccumulator {
    pub failure_diagnostic: Option<FailureDiagnostic>,
    pub session_id: Option<String>,
    pub summary: Option<String>,
    pub is_error: Option<bool>,
    pub num_turns: Option<u64>,
    pub total_cost_usd: Option<f64>,
    pub observed_model: Option<ObservedModel>,
    pub usage: Option<Usage>,
    pub denials: Vec<Denial>,
    pub denial_ids: BTreeSet<String>,
    pub mcp_servers: Option<JsonText>,
    pub available_tool_count: Option<u64>,
    pub terminal: Option<TerminalResult>,
    pub saw_final_message: bool,
    pub notices: Vec<String>,
    pub unparsable_lines: u64,
    pub result_count: u64,
    pub turn_open: bool,
    pub turn: turn_records::TurnFacts,
    pub latest_result: Option<TerminalResult>,
    pub background_open: BTreeSet<String>,
    pub background_details: BTreeMap<String, String>,
    pub error_result_seen: bool,
    pub background_abandoned: bool,
}
impl StreamAccumulator {
    /// The backend-generic part of Python `ingest`.
    pub fn apply(&mut self, record: StreamRecord) {
        match record {
            StreamRecord::Turn(turn) => self.apply_turn(turn),
            StreamRecord::Session(id) => {
                if self.session_id.is_none() && !id.is_empty() {
                    self.session_id = Some(id);
                }
            }
            StreamRecord::TurnActivity => self.turn_open = true,
            StreamRecord::Diagnostic(d) => {
                if self.failure_diagnostic.is_none() {
                    self.failure_diagnostic = Some(d);
                    self.error_result_seen = true;
                }
            }
            StreamRecord::Init {
                mcp_servers,
                tool_count,
                model,
            } => {
                if mcp_servers.is_some() {
                    self.mcp_servers = mcp_servers;
                }
                if tool_count.is_some() {
                    self.available_tool_count = tool_count;
                }
                if let Some(model) = model {
                    self.observe_model(model);
                }
            }
            StreamRecord::BackgroundOpened { id, description } => {
                self.background_open.insert(id.clone());
                if self.background_details.len() < BACKGROUND_DETAILS_MAX {
                    self.background_details.entry(id).or_insert(description);
                }
            }
            StreamRecord::BackgroundClosed(id) => {
                self.background_open.remove(&id);
            }
            StreamRecord::Denials(all) => self.denials = all,
            StreamRecord::Result(r) => self.result(r),
            StreamRecord::FinalMessage(text) => {
                self.summary = Some(text);
                self.saw_final_message = true;
            }
            StreamRecord::TurnCompleted { usage } => self.turn_completed(usage),
            StreamRecord::ProvisionalError { subtype } => self.provisional_error(subtype),
            StreamRecord::RunFailed { subtype } => self.run_failed(subtype),
            StreamRecord::Notice(n) => {
                if self.notices.len() < NOTICE_MAX {
                    self.notices.push(n);
                }
            }
            StreamRecord::Unparsable => {
                self.unparsable_lines = self.unparsable_lines.saturating_add(1);
            }
        }
    }
    fn observe_model(&mut self, model: String) {
        self.observed_model = Some(match self.observed_model.take() {
            None => ObservedModel {
                model: Some(model),
                provenance: "harness_initialization_event",
            },
            Some(seen) if seen.model.as_deref() == Some(model.as_str()) => seen,
            Some(_) => ObservedModel {
                model: None,
                provenance: "harness_initialization_event_mixed",
            },
        });
    }
    fn result(&mut self, r: ResultFacts) {
        self.result_count = self.result_count.saturating_add(1);
        self.turn_open = false;
        self.saw_final_message = true;
        self.summary = r.summary;
        let bad = r.terminal.is_error || r.terminal.class != ResultClass::Success;
        self.latest_result = Some(r.terminal.clone());
        if !self.error_result_seen {
            self.is_error = Some(r.terminal.is_error);
            self.terminal = Some(r.terminal);
        }
        if bad {
            self.error_result_seen = true;
        }
        if let Some(n) = r.num_turns
            && let Some(sum) = self.num_turns.unwrap_or(0).checked_add(n)
        {
            self.num_turns = Some(sum);
        }
        if r.cost.is_some_and(f64::is_finite) {
            self.total_cost_usd = r.cost;
        }
        if let Some(delta) = r.usage {
            self.usage.get_or_insert_with(Usage::default).merge(delta);
        }
        self.denial_ids.extend(r.denial_ids);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use crate::stream_observation::*;

    fn terminal(class: ResultClass, is_error: bool) -> TerminalResult {
        TerminalResult {
            subtype: "x".to_owned(),
            is_error,
            class,
        }
    }
    fn facts(class: ResultClass, is_error: bool) -> ResultFacts {
        ResultFacts {
            terminal: terminal(class, is_error),
            summary: None,
            num_turns: None,
            cost: None,
            usage: None,
            denial_ids: Vec::new(),
        }
    }
    fn ok() -> ResultFacts {
        facts(ResultClass::Success, false)
    }
    fn err() -> ResultFacts {
        facts(ResultClass::Error, true)
    }
    fn diag(reason: &'static str) -> FailureDiagnostic {
        FailureDiagnostic {
            category: "usage_limit",
            reason,
            source: DiagnosticSource::Stderr,
            reset_at: None,
        }
    }
    fn apply_all(records: Vec<StreamRecord>) -> StreamAccumulator {
        let mut acc = StreamAccumulator::default();
        for r in records {
            acc.apply(r);
        }
        acc
    }
    fn init_model(m: &str) -> StreamRecord {
        StreamRecord::Init {
            mcp_servers: None,
            tool_count: None,
            model: Some(m.to_owned()),
        }
    }

    #[test]
    fn first_diagnostic_wins_and_marks_error_seen() {
        let acc = apply_all(vec![
            StreamRecord::Diagnostic(diag("first")),
            StreamRecord::Diagnostic(diag("second")),
        ]);
        assert_eq!(acc.failure_diagnostic.unwrap().reason, "first");
        assert!(acc.error_result_seen);
    }

    #[test]
    fn diagnostic_blocks_later_result_from_setting_terminal() {
        let acc = apply_all(vec![
            StreamRecord::Diagnostic(diag("d")),
            StreamRecord::Result(ok()),
        ]);
        assert!(acc.terminal.is_none());
        assert!(acc.is_error.is_none());
        assert!(acc.saw_final_message);
        assert_eq!(acc.latest_result.unwrap().class, ResultClass::Success);
    }

    #[test]
    fn first_session_id_is_kept_and_empty_is_ignored() {
        let acc = apply_all(vec![
            StreamRecord::Session(String::new()),
            StreamRecord::Session("a".into()),
            StreamRecord::Session("b".into()),
        ]);
        assert_eq!(acc.session_id.as_deref(), Some("a"));
        assert_eq!(
            apply_all(vec![StreamRecord::Session(String::new())]).session_id,
            None
        );
    }

    #[test]
    fn later_success_does_not_overwrite_error_terminal() {
        let acc = apply_all(vec![
            StreamRecord::Result(err()),
            StreamRecord::Result(ok()),
        ]);
        assert_eq!(acc.is_error, Some(true));
        assert_eq!(acc.terminal.as_ref().unwrap().class, ResultClass::Error);
        assert_eq!(
            acc.latest_result.as_ref().unwrap().class,
            ResultClass::Success
        );
        assert_eq!(acc.result_count, 2);
    }

    #[test]
    fn error_after_success_replaces_terminal_then_sticks() {
        let acc = apply_all(vec![
            StreamRecord::Result(ok()),
            StreamRecord::Result(err()),
            StreamRecord::Result(ok()),
        ]);
        assert_eq!(acc.is_error, Some(true));
        assert_eq!(acc.terminal.unwrap().class, ResultClass::Error);
    }

    #[test]
    fn turn_cap_result_is_sticky_even_when_not_is_error() {
        let acc = apply_all(vec![
            StreamRecord::Result(facts(ResultClass::TurnCap, false)),
            StreamRecord::Result(ok()),
        ]);
        assert_eq!(acc.terminal.unwrap().class, ResultClass::TurnCap);
        assert_eq!(acc.is_error, Some(false));
    }

    #[test]
    fn summary_is_replaced_by_each_result() {
        let mut a = ok();
        a.summary = Some("one".into());
        let acc = apply_all(vec![StreamRecord::Result(a), StreamRecord::Result(ok())]);
        assert_eq!(acc.summary, None);
    }

    #[test]
    fn num_turns_sum_and_overflow_keeps_last_good_total() {
        let with = |n| ResultFacts {
            num_turns: Some(n),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Result(with(2)),
            StreamRecord::Result(ok()),
            StreamRecord::Result(with(3)),
        ]);
        assert_eq!(acc.num_turns, Some(5));
        let acc = apply_all(vec![
            StreamRecord::Result(with(u64::MAX)),
            StreamRecord::Result(with(1)),
        ]);
        assert_eq!(acc.num_turns, Some(u64::MAX));
        assert_eq!(apply_all(vec![StreamRecord::Result(ok())]).num_turns, None);
    }

    #[test]
    fn cost_is_latest_and_non_finite_or_missing_is_ignored() {
        let with = |c| ResultFacts {
            cost: Some(c),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Result(with(1.0)),
            StreamRecord::Result(with(2.5)),
            StreamRecord::Result(with(f64::NAN)),
            StreamRecord::Result(with(f64::INFINITY)),
            StreamRecord::Result(ok()),
        ]);
        assert_eq!(acc.total_cost_usd, Some(2.5));
        let acc = apply_all(vec![StreamRecord::Result(with(f64::NAN))]);
        assert_eq!(acc.total_cost_usd, None);
    }

    #[test]
    fn same_model_keeps_provenance_and_different_becomes_mixed() {
        let acc = apply_all(vec![init_model("m1"), init_model("m1")]);
        let seen = acc.observed_model.unwrap();
        assert_eq!(seen.model.as_deref(), Some("m1"));
        assert_eq!(seen.provenance, "harness_initialization_event");
        let acc = apply_all(vec![init_model("m1"), init_model("m2")]);
        let seen = acc.observed_model.unwrap();
        assert_eq!(seen.model, None);
        assert_eq!(seen.provenance, "harness_initialization_event_mixed");
        let acc = apply_all(vec![init_model("m1"), init_model("m2"), init_model("m1")]);
        assert_eq!(acc.observed_model.unwrap().model, None);
    }

    #[test]
    fn init_updates_servers_and_tool_count_only_when_present() {
        let acc = apply_all(vec![
            StreamRecord::Init {
                mcp_servers: Some(JsonText("[]".into())),
                tool_count: Some(4),
                model: None,
            },
            StreamRecord::Init {
                mcp_servers: None,
                tool_count: None,
                model: None,
            },
        ]);
        assert_eq!(acc.mcp_servers, Some(JsonText("[]".into())));
        assert_eq!(acc.available_tool_count, Some(4));
        assert!(acc.observed_model.is_none());
    }

    #[test]
    fn background_open_close_tracks_ids() {
        let open = |id: &str, d: &str| StreamRecord::BackgroundOpened {
            id: id.into(),
            description: d.into(),
        };
        let acc = apply_all(vec![
            open("a", "first"),
            open("b", "bee"),
            open("a", "second"),
            StreamRecord::BackgroundClosed("b".into()),
            StreamRecord::BackgroundClosed("missing".into()),
        ]);
        assert_eq!(acc.background_open.iter().collect::<Vec<_>>(), vec!["a"]);
        assert_eq!(acc.background_details["a"], "first");
        assert_eq!(acc.background_details["b"], "bee");
    }

    #[test]
    fn background_details_are_capped_at_one_hundred() {
        let mut acc = StreamAccumulator::default();
        for i in 0..105 {
            acc.apply(StreamRecord::BackgroundOpened {
                id: format!("id{i:03}"),
                description: "d".into(),
            });
        }
        assert_eq!(acc.background_open.len(), 105);
        assert_eq!(acc.background_details.len(), 100);
        assert!(!acc.background_details.contains_key("id104"));
    }

    #[test]
    fn unparsable_lines_are_counted() {
        let acc = apply_all(vec![StreamRecord::Unparsable, StreamRecord::Unparsable]);
        assert_eq!(acc.unparsable_lines, 2);
    }

    #[test]
    fn turn_activity_opens_and_result_closes_turn() {
        let mut acc = StreamAccumulator::default();
        assert!(!acc.turn_open);
        acc.apply(StreamRecord::TurnActivity);
        assert!(acc.turn_open);
        acc.apply(StreamRecord::Result(ok()));
        assert!(!acc.turn_open);
        acc.apply(StreamRecord::TurnActivity);
        assert!(acc.turn_open);
    }

    #[test]
    fn denials_replace_and_denial_ids_accumulate() {
        let d = |id: &str| Denial {
            tool_use_id: Some(id.into()),
            body: JsonText("{}".into()),
        };
        let with_ids = |ids: &[&str]| ResultFacts {
            denial_ids: ids.iter().map(|s| (*s).to_owned()).collect(),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Denials(vec![d("a"), d("b")]),
            StreamRecord::Denials(vec![d("c")]),
            StreamRecord::Result(with_ids(&["x", "y"])),
            StreamRecord::Result(with_ids(&["y", "z"])),
        ]);
        assert_eq!(acc.denials, vec![d("c")]);
        assert_eq!(acc.denial_ids.len(), 3);
    }

    #[test]
    fn notices_are_appended_in_order() {
        let acc = apply_all(vec![
            StreamRecord::Notice("a".into()),
            StreamRecord::Notice("b".into()),
        ]);
        assert_eq!(acc.notices, vec!["a", "b"]);
    }
}
