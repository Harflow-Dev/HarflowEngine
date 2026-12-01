//! Private typed row codec for complete statistics facts.
use hf_domain::{
    ctl::{statistics::StatFacts, task_rows::ChainRoot},
    task_read::TaskId,
};
use serde_json::Value;

pub const STATISTICS_INDEX_FORMAT: &[u8] = b"harflow.statistics.clean-facts.v1";

/// Applies the same source size policy as the ordinary Statistics reader.
pub fn oversized_statistics_source(facts: &StatFacts) -> bool {
    super::feed_docs::oversized_statistics_source(facts)
}

/// Encodes the canonical facts as a fixed-width, versioned-by-metadata JSON tuple.
pub fn encode_statistics_index_row(facts: &StatFacts) -> Option<Vec<u8>> {
    let chain_root = facts.chain_root.raw().map(str::to_string);
    let values = vec![
        Value::String(facts.id.as_str().to_string()),
        Value::String(facts.status.clone()),
        Value::String(facts.started_at.clone()),
        Value::from(facts.started_at_us),
        optional_string(facts.finished_at.as_ref()),
        optional_i64(facts.finished_at_us),
        optional_i64(facts.exit_code),
        optional_string(facts.title.as_ref()),
        Value::String(facts.backend.clone()),
        optional_string(facts.model.as_ref()),
        Value::String(facts.repo_path.clone()),
        facts
            .continuation_of
            .as_ref()
            .map_or(Value::Null, |id| Value::String(id.as_str().to_string())),
        chain_root.map_or(Value::Null, Value::String),
    ];
    serde_json::to_vec(&Value::Array(values)).ok()
}

/// Decodes only the exact tuple shape and field types emitted by the encoder.
pub fn decode_statistics_index_row(task: TaskId, bytes: &[u8]) -> Option<StatFacts> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let mut fields = match value {
        Value::Array(fields) if fields.len() == 13 => fields.into_iter(),
        _ => return None,
    };
    let id = TaskId::new(string(fields.next()?)?).ok()?;
    if id != task {
        return None;
    }
    let status = string(fields.next()?)?;
    let started_at = string(fields.next()?)?;
    let started_at_us = integer(fields.next()?)?;
    let finished_at = optional_string_value(fields.next()?)?;
    let finished_at_us = optional_integer(fields.next()?)?;
    let exit_code = optional_integer(fields.next()?)?;
    let title = optional_string_value(fields.next()?)?;
    let backend = string(fields.next()?)?;
    let model = optional_string_value(fields.next()?)?;
    let repo_path = string(fields.next()?)?;
    let continuation_of = match optional_string_value(fields.next()?)? {
        Some(value) => Some(TaskId::new(value).ok()?),
        None => None,
    };
    let raw_chain = optional_string_value(fields.next()?)?;
    let chain_root = ChainRoot::qualify(raw_chain);
    Some(StatFacts {
        id,
        status,
        started_at,
        started_at_us,
        finished_at,
        finished_at_us,
        exit_code,
        title,
        backend,
        model,
        repo_path,
        continuation_of,
        chain_root,
    })
}

fn optional_string(value: Option<&String>) -> Value {
    value.map_or(Value::Null, |text| Value::String(text.clone()))
}

fn optional_i64(value: Option<i64>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn string(value: Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn integer(value: Value) -> Option<i64> {
    match value {
        Value::Number(value) => value.as_i64(),
        _ => None,
    }
}

fn optional_string_value(value: Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(value) => Some(Some(value)),
        _ => None,
    }
}

fn optional_integer(value: Value) -> Option<Option<i64>> {
    match value {
        Value::Null => Some(None),
        Value::Number(value) => value.as_i64().map(Some),
        _ => None,
    }
}
