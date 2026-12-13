//! Per-result usage accumulation. Evidence: HarflowMCP 3ce4b9d backends/claude.py `_merge_usage`.
use crate::stream_observation::JsonText;
use std::collections::BTreeMap;

/// Per-result usage: token counts add up; any other key (or a non-count token value) replaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageDelta {
    pub tokens: Vec<(&'static str, u64)>,
    pub other: Vec<(String, JsonText)>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub tokens: BTreeMap<String, u64>,
    pub other: BTreeMap<String, JsonText>,
}
impl Usage {
    pub(crate) fn merge(&mut self, delta: UsageDelta) {
        for (key, value) in delta.tokens {
            let entry = self.tokens.entry(key.to_owned()).or_insert(0);
            if let Some(sum) = entry.checked_add(value) {
                *entry = sum;
            }
            self.other.remove(key);
        }
        for (key, value) in delta.other {
            self.tokens.remove(&key);
            self.other.insert(key, value);
        }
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
    fn apply_all(records: Vec<StreamRecord>) -> StreamAccumulator {
        let mut acc = StreamAccumulator::default();
        for r in records {
            acc.apply(r);
        }
        acc
    }

    #[test]
    fn token_fields_sum_and_other_keys_are_replaced() {
        let delta = |tokens: Vec<(&'static str, u64)>, other: Vec<(&str, &str)>| ResultFacts {
            usage: Some(UsageDelta {
                tokens,
                other: other
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), JsonText(v.to_owned())))
                    .collect(),
            }),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Result(delta(vec![("input", 3)], vec![("tier", "\"a\"")])),
            StreamRecord::Result(delta(
                vec![("input", 4), ("output", 1)],
                vec![("tier", "\"b\"")],
            )),
        ]);
        let usage = acc.usage.unwrap();
        assert_eq!(usage.tokens["input"], 7);
        assert_eq!(usage.tokens["output"], 1);
        assert_eq!(usage.other["tier"], JsonText("\"b\"".into()));
    }

    #[test]
    fn token_sum_overflow_keeps_previous_value() {
        let t = |n| ResultFacts {
            usage: Some(UsageDelta {
                tokens: vec![("input", n)],
                other: Vec::new(),
            }),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Result(t(u64::MAX)),
            StreamRecord::Result(t(1)),
        ]);
        assert_eq!(acc.usage.unwrap().tokens["input"], u64::MAX);
    }

    #[test]
    fn non_count_token_value_moves_key_out_of_tokens_and_back() {
        let tokens = |n| ResultFacts {
            usage: Some(UsageDelta {
                tokens: vec![("input", n)],
                other: Vec::new(),
            }),
            ..ok()
        };
        let other = ResultFacts {
            usage: Some(UsageDelta {
                tokens: Vec::new(),
                other: vec![("input".to_owned(), JsonText("\"n/a\"".into()))],
            }),
            ..ok()
        };
        let acc = apply_all(vec![
            StreamRecord::Result(tokens(5)),
            StreamRecord::Result(other),
        ]);
        let usage = acc.usage.as_ref().unwrap();
        assert!(!usage.tokens.contains_key("input"));
        assert_eq!(usage.other["input"], JsonText("\"n/a\"".into()));
        let mut acc = acc;
        acc.apply(StreamRecord::Result(tokens(2)));
        let usage = acc.usage.unwrap();
        assert_eq!(usage.tokens["input"], 2);
        assert!(!usage.other.contains_key("input"));
    }

    #[test]
    fn result_without_usage_leaves_usage_none() {
        assert!(apply_all(vec![StreamRecord::Result(ok())]).usage.is_none());
    }
}
