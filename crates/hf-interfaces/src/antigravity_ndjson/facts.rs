//! Evidence: HarflowMCP 3ce4b9d backends/{antigravity,base,workflow_diagnostics}.py.
use super::nonempty;
use crate::{
    py_json::{py_dumps, py_truthy},
    stream_diagnostics::{diagnostic, error_envelope},
    stream_events::truncate_head,
    stream_line::chars,
};
use hf_domain::{
    stream_observation::{
        Denial, FailureDiagnostic, FinishedTurn, JsonText, ResultClass, StreamAccumulator,
        StreamRecord, TerminalResult, TurnRecord, Usage,
    },
    usage_limit::{USAGE_CODES, contains_word},
};
use serde_json::{Map, Value, json};

const MAX_DENIALS: usize = 64;
const MAX_DENIAL_BYTES: usize = 8 * 1024;
pub(super) const MAX_NOTICES: usize = 100;

pub(super) fn observe_result(result: &Value, acc: &mut StreamAccumulator) {
    if let Some(diagnostic) = result_diagnostic(result) {
        acc.apply(StreamRecord::Diagnostic(diagnostic));
    }
    let is_error = result["status"] != "SUCCESS";
    let terminal = TerminalResult {
        subtype: chars(result["status"].as_str().unwrap_or("unknown"), 100),
        is_error,
        class: if is_error {
            ResultClass::Error
        } else {
            ResultClass::Success
        },
    };
    acc.apply(StreamRecord::Turn(TurnRecord::Finished(FinishedTurn {
        terminal,
        answer: nonempty(&result["response"]).map(str::to_owned),
        num_turns: result["num_turns"].as_u64(),
        usage: result["usage"].as_object().map(usage),
    })));
    for notice in notices(result).take(MAX_NOTICES) {
        acc.apply(StreamRecord::Notice(notice));
    }
    let remaining = MAX_DENIALS.saturating_sub(acc.denials.len());
    acc.denials
        .extend(denied(result).iter().take(remaining).map(denial));
}

fn result_diagnostic(result: &Value) -> Option<FailureDiagnostic> {
    const SOURCE: &str = "stream:result";
    if result["status"] != "ERROR" || py_truthy(&result["denied_actions"]) {
        return None;
    }
    match &result["error"] {
        Value::Object(error) => error_envelope(error, SOURCE, None),
        Value::String(error)
            if !["401", "403", "model_not_found"]
                .iter()
                .any(|word| contains_word(error, word))
                && USAGE_CODES.iter().any(|word| contains_word(error, word)) =>
        {
            Some(diagnostic(SOURCE, None))
        }
        _ => None,
    }
}

fn usage(object: &Map<String, Value>) -> Usage {
    const TOKEN_KEYS: [&str; 5] = [
        "input_tokens",
        "output_tokens",
        "thinking_tokens",
        "cache_read_tokens",
        "total_tokens",
    ];
    let mut usage = Usage::default();
    for (key, value) in object {
        if let Some(count) = value
            .as_u64()
            .filter(|_| TOKEN_KEYS.contains(&key.as_str()))
        {
            usage.tokens.insert(key.clone(), count);
        } else {
            usage
                .other
                .insert(key.clone(), JsonText(py_dumps(value, false)));
        }
    }
    usage
}

pub(super) fn denied(result: &Value) -> &[Value] {
    result["denied_actions"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

pub(super) fn notices(result: &Value) -> impl Iterator<Item = String> + '_ {
    nonempty(&result["error"])
        .filter(|_| result["status"] != "SUCCESS")
        .into_iter()
        .map(|error| chars(error, 4096))
        .chain(denied(result).iter().map(denial_notice))
}

fn denial_notice(entry: &Value) -> String {
    let text = if let Some(action) = nonempty(&entry["action"]) {
        let name = nonempty(&entry["display_name"]).map_or_else(
            || action.to_owned(),
            |display| format!("{action} ({display})"),
        );
        format!("agy auto-denied {name}: headless mode cannot prompt for it")
    } else if entry.is_object() {
        format!("agy denied an action: {}", py_dumps(entry, false))
    } else {
        "agy denied an action: headless mode cannot prompt for it".into()
    };
    chars(&text, 4096)
}

fn classify(object: &mut Map<String, Value>) {
    object.insert("denial_category".into(), json!("unclassified"));
    object.insert(
        "denial_remedy".into(),
        json!("Inspect the refusal text. No remedy is inferred."),
    );
    object.insert(
        "classification_basis".into(),
        json!({"reason": "backend_unmeasured"}),
    );
}

fn denial(entry: &Value) -> Denial {
    let mut body = entry.clone();
    if let Some(object) = body.as_object_mut() {
        classify(object);
    }
    let mut text = py_dumps(&body, false);
    if text.len() > MAX_DENIAL_BYTES {
        let mut reduced = Map::new();
        reduced.insert("truncated".into(), json!(true));
        if entry.is_object() {
            for key in ["action", "display_name"] {
                if let Some(value) = entry[key].as_str() {
                    reduced.insert(key.into(), json!(truncate_head(value, 1024)));
                }
            }
            classify(&mut reduced);
        }
        text = py_dumps(&Value::Object(reduced), false);
    }
    Denial {
        tool_use_id: None,
        body: JsonText(text),
    }
}
