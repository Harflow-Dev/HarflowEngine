//! Text and value helpers of the workflow documents: the message of a definition input that
//! was not read as JSON, and the conversion of a read error's data.
use crate::workflow::json_text::ParseError;
use hf_domain::workflow::json::{Json, JsonInt, JsonObject};
use serde_json::Value;

/// The digits of the first integer literal over the limit, outside strings and floats.
fn first_long_integer(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
                index += 1;
            }
            b'0'..=b'9' => {
                let start = index;
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                let fraction = index < bytes.len() && matches!(bytes[index], b'.' | b'e' | b'E');
                let tail = start > 0 && matches!(bytes[start - 1], b'.' | b'e' | b'E' | b'+');
                let length = index - start;
                if length > hf_domain::workflow::vocab::INT_DIGIT_LIMIT && !fraction && !tail {
                    return length;
                }
            }
            _ => index += 1,
        }
    }
    hf_domain::workflow::vocab::INT_DIGIT_LIMIT + 1
}

/// The text of a definition input that was not read as JSON.
pub(super) fn parse_message(error: ParseError, text: &str) -> String {
    match error {
        ParseError::TooLarge => "Workflow definition is larger than 1048576 bytes".to_string(),
        ParseError::TooDeep => "Workflow definition nests deeper than 64 levels".to_string(),
        ParseError::IntegerTooLong => format!(
            "Exceeds the limit ({} digits) for integer string conversion: value has {} digits; use sys.set_int_max_str_digits() to increase the limit",
            hf_domain::workflow::vocab::INT_DIGIT_LIMIT,
            first_long_integer(text)
        ),
        ParseError::LoneSurrogate => "Lone surrogate in workflow definition text".to_string(),
        ParseError::Syntax(at) => {
            let before = &text.as_bytes()[..at.min(text.len())];
            let line = before.iter().filter(|b| **b == b'\n').count() + 1;
            let start = before
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |i| i + 1);
            let column = text
                .get(start..at.min(text.len()))
                .map_or(at - start, |slice| slice.chars().count())
                + 1;
            format!("Expecting value: line {line} column {column} (char {at})")
        }
    }
}

pub(super) fn from_value(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(flag) => Json::Bool(*flag),
        Value::Number(number) => number
            .as_i64()
            .map(Json::int)
            .or_else(|| {
                number
                    .as_u64()
                    .and_then(|big| JsonInt::parse(false, &big.to_string()))
                    .map(Json::Int)
            })
            .unwrap_or_else(|| Json::Float(number.as_f64().unwrap_or(0.0))),
        Value::String(text) => Json::text(text),
        Value::Array(items) => Json::Array(items.iter().map(from_value).collect()),
        Value::Object(map) => Json::Object(JsonObject::from_entries(
            map.iter()
                .map(|(key, item)| (key.clone(), from_value(item)))
                .collect(),
        )),
    }
}
