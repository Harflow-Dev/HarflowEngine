//! What earlier results of the process reported, so that agy's running totals and denial lists are read once.
//! Departs from HarflowMCP; measured with agy 1.2.14 and 1.6.4 (docs/migration-receipts/P25b.md).
use super::facts::{TOKEN_KEYS, denied, usage};
use crate::py_json::{py_dumps, py_truthy};
use hf_domain::stream_observation::Usage;
use serde_json::Value;
use std::collections::HashSet;

const DENIAL_BYTES: usize = 1 << 20;

/// One agy process serves one conversation, so nothing here is kept per conversation.
#[derive(Default)]
pub(super) struct History {
    denials: HashSet<String>,
    denial_bytes: usize,
    failed_tool: bool,
    totals: Totals,
}

pub(super) struct ResultHistory<'a> {
    pub(super) new_denials: Vec<&'a Value>,
    pub(super) veto_diagnostic: bool,
    pub(super) usage: Option<Usage>,
    pub(super) num_turns: Option<u64>,
}

impl History {
    pub(super) fn step(&mut self, step: &Value) {
        self.failed_tool |= step["step_type"] == "tool" && step["state"] == "ERROR";
        self.totals.step(step);
    }

    pub(super) fn result<'a>(&mut self, result: &'a Value) -> ResultHistory<'a> {
        let mut entries = Vec::new();
        let mut remembered = HashSet::new();
        for entry in denied(result) {
            let text = py_dumps(entry, false);
            if self.denials.contains(&text) {
                continue;
            }
            entries.push(entry);
            let bytes = text.len();
            if bytes <= DENIAL_BYTES - self.denial_bytes && remembered.insert(text) {
                self.denial_bytes += bytes;
            }
        }
        self.denials.extend(remembered);

        let failed_tool = std::mem::take(&mut self.failed_tool);
        let denials = &result["denied_actions"];
        let veto_diagnostic =
            py_truthy(denials) && (!denials.is_array() || !entries.is_empty() || failed_tool);
        let mut usage = result["usage"].as_object().map(usage);
        let mut num_turns = result["num_turns"].as_u64();
        self.totals.adjust(&mut usage, &mut num_turns);
        ResultHistory {
            new_denials: entries,
            veto_diagnostic,
            usage,
            num_turns,
        }
    }
}

#[derive(Default)]
struct Totals {
    resumed: Option<bool>,
    last_response: Option<u64>,
    incomplete: bool,
    sums: Option<[Option<u64>; TOKEN_KEYS.len()]>,
    earlier: Option<Earlier>,
}

#[derive(Default)]
struct Earlier {
    tokens: [Option<u64>; TOKEN_KEYS.len()],
    turns: Option<u64>,
}

impl Totals {
    fn step(&mut self, step: &Value) {
        if self.earlier.is_some() || self.incomplete {
            return;
        }
        let index = step["step_index"].as_u64();
        match step["step_type"].as_str() {
            Some("user_input") => {
                self.resumed
                    .get_or_insert(index.is_some_and(|index| index > 0));
            }
            Some("agent_response") if step["state"] == "DONE" => {
                self.response(step, index);
            }
            _ => {}
        }
    }

    fn response(&mut self, step: &Value, index: Option<u64>) {
        let Some(index) = index else {
            self.incomplete = true;
            return;
        };
        if self.last_response.is_some_and(|last| index <= last) {
            return;
        }
        self.last_response = Some(index);
        let Some(usage) = step["usage"].as_object() else {
            self.incomplete = true;
            return;
        };
        let sums = self.sums.get_or_insert([Some(0); TOKEN_KEYS.len()]);
        for (sum, key) in sums.iter_mut().zip(TOKEN_KEYS) {
            *sum = sum
                .zip(usage.get(key).and_then(Value::as_u64))
                .map(|(sum, count)| sum.saturating_add(count));
        }
    }

    fn adjust(&mut self, usage: &mut Option<Usage>, turns: &mut Option<u64>) {
        // Fixed at the first result, whose steps are all known; later results reuse the same offsets.
        let earlier = self.earlier.get_or_insert_with(|| {
            let mut earlier = Earlier::default();
            if self.resumed == Some(true)
                && !self.incomplete
                && let Some(sums) = self.sums
            {
                if let Some(usage) = usage.as_ref() {
                    for ((offset, sum), key) in earlier.tokens.iter_mut().zip(sums).zip(TOKEN_KEYS)
                    {
                        *offset = usage
                            .tokens
                            .get(key)
                            .zip(sum)
                            .map(|(total, sum)| total.saturating_sub(sum));
                    }
                }
                earlier.turns = turns.filter(|count| *count > 0).map(|count| count - 1);
            }
            earlier
        });
        if let Some(usage) = usage {
            for (key, offset) in TOKEN_KEYS.into_iter().zip(earlier.tokens) {
                if let Some(offset) = offset
                    && let Some(count) = usage.tokens.get_mut(key)
                {
                    *count = count.saturating_sub(offset);
                }
            }
        }
        if let Some(offset) = earlier.turns
            && let Some(count) = turns
        {
            *count = count.saturating_sub(offset);
        }
    }
}
