//! The UTF-8 storage budget includes JSON quotes, escapes and default separators.
use std::collections::BTreeSet;

use super::RunReason;
use super::check::{Check, require};
use crate::workflow::{json::Json, tree::text};

fn string_len(value: &str) -> usize {
    2 + value
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            c if c < ' ' => 6,
            c => c.len_utf8(),
        })
        .sum::<usize>()
}

fn float_len(value: f64) -> usize {
    let sign = usize::from(value.is_sign_negative());
    if value == 0.0 {
        return sign + 3;
    }
    // Display provides the shortest round-trippable digits in fixed notation.
    // Python uses the same digit count with different exponent cutoffs.
    let fixed = value.abs().to_string();
    let (whole, fraction) = fixed.split_once('.').unwrap_or((&fixed, ""));
    if whole == "0" {
        let significant = fraction.trim_start_matches('0');
        let places = fraction.len() - significant.len() + 1;
        if places >= 5 {
            return sign
                + significant.len()
                + usize::from(significant.len() > 1)
                + 2
                + places.to_string().len().max(2);
        }
    } else if whole.len() >= 17 {
        let digits = whole.trim_end_matches('0').len();
        let exponent = whole.len() - 1;
        return sign + digits + usize::from(digits > 1) + 2 + exponent.to_string().len().max(2);
    }
    sign + fixed.len() + if fraction.is_empty() { 2 } else { 0 }
}

fn separators(len: usize) -> usize {
    2 + len.saturating_sub(1) * 2
}

fn json_len(value: &Json) -> usize {
    match value {
        Json::Null | Json::Bool(true) => 4,
        Json::Bool(false) => 5,
        Json::Int(n) => n.digits().len() + usize::from(n.is_negative()),
        Json::Float(n) => float_len(*n),
        Json::Str(s) => string_len(s),
        Json::Array(items) => separators(items.len()) + items.iter().map(json_len).sum::<usize>(),
        Json::Object(map) => {
            separators(map.len())
                + map
                    .iter()
                    .map(|(key, item)| string_len(key) + 2 + json_len(item))
                    .sum::<usize>()
        }
    }
}

pub(super) fn history(value: &Json) -> Check {
    let budget = || RunReason::HistoryBudget;
    let items = value.as_array().ok_or_else(budget)?;
    require(items.len() <= 100 && json_len(value) <= 256 * 1024, budget)?;
    let mut ids = BTreeSet::new();
    for item in items {
        let id = item
            .as_object()
            .and_then(|map| map.get("interaction_id"))
            .and_then(Json::as_str)
            .ok_or_else(budget)?;
        require(ids.insert(id), budget)?;
    }
    for item in items {
        let map = item.as_object().ok_or(RunReason::HistoryFields)?;
        let keys = [
            "interaction_id",
            "action",
            "answer",
            "answered_by",
            "answered_at",
            "workflow_run_id",
        ];
        require(
            map.len() == keys.len() + usize::from(map.contains_key("answer_truncated"))
                && keys.iter().all(|key| map.contains_key(key)),
            || RunReason::HistoryFields,
        )?;
        require(
            map.get("answer_truncated")
                .is_none_or(|v| *v == Json::Bool(true)),
            || RunReason::HistoryTruncation,
        )?;
        require(text(map, "answer").len() <= 64 * 1024, || {
            RunReason::HistoryAnswer
        })?;
        let answered = match map.get("answered_at") {
            Some(Json::Float(n)) => *n > 0.0,
            Some(Json::Int(n)) => !n.is_negative() && !n.is_zero(),
            _ => false,
        };
        require(
            !text(map, "interaction_id").is_empty()
                && ["resume", "recover", "revise_goal"].contains(&text(map, "action"))
                && ["caller", "monitor"].contains(&text(map, "answered_by"))
                && answered,
            || RunReason::HistoryReceipt,
        )?;
    }
    Ok(())
}
