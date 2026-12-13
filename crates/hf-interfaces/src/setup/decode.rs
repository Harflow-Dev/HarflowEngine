//! JSON and TOML text into the neutral value setup reads. Decoder messages are this engine's own.
use hf_domain::setup::value::ConfigValue;
use serde_json::Value;
use std::collections::BTreeMap;
use toml::de::{DeTable, DeValue};

fn from_json(value: Value) -> ConfigValue {
    match value {
        Value::Null => ConfigValue::Null,
        Value::Bool(flag) => ConfigValue::Bool(flag),
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
            .map_or_else(
                || ConfigValue::Float(number.as_f64().unwrap_or(f64::NAN)),
                ConfigValue::Int,
            ),
        Value::String(text) => ConfigValue::Text(text),
        Value::Array(items) => ConfigValue::Array(items.into_iter().map(from_json).collect()),
        Value::Object(map) => {
            ConfigValue::Object(map.into_iter().map(|(k, v)| (k, from_json(v))).collect())
        }
    }
}

/// `json.loads` for the cases that matter: duplicate keys keep the last. Python's `NaN` and
/// `Infinity` and lone surrogate escapes are refused here.
pub fn json(text: &str) -> Result<ConfigValue, String> {
    serde_json::from_str::<Value>(text)
        .map(from_json)
        .map_err(|error| error.to_string())
}

fn from_toml(value: &DeValue<'_>) -> ConfigValue {
    match value {
        DeValue::String(text) => ConfigValue::Text(text.to_string()),
        DeValue::Integer(number) => match i128::from_str_radix(number.as_str(), number.radix()) {
            Ok(parsed) => ConfigValue::Int(parsed),
            Err(_) => ConfigValue::Float(number.as_str().parse().unwrap_or(f64::NAN)),
        },
        DeValue::Float(number) => {
            ConfigValue::Float(number.as_str().replace('_', "").parse().unwrap_or(f64::NAN))
        }
        DeValue::Boolean(flag) => ConfigValue::Bool(*flag),
        DeValue::Datetime(stamp) => ConfigValue::Text(stamp.to_string()),
        DeValue::Array(items) => ConfigValue::Array(
            items
                .into_iter()
                .map(|item| from_toml(item.get_ref()))
                .collect(),
        ),
        DeValue::Table(table) => ConfigValue::Object(table_members(table)),
    }
}

fn table_members(table: &DeTable<'_>) -> BTreeMap<String, ConfigValue> {
    table
        .iter()
        .map(|(key, value)| (key.get_ref().to_string(), from_toml(value.get_ref())))
        .collect()
}

/// `line` and `column` of a byte offset, counting from 1 and in characters, as tomllib reports them.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let head = &text[..offset.min(text.len())];
    let line = head.matches('\n').count() + 1;
    let column = head
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

/// TOML text into an object, with tomllib's `(at line L, column C)` suffix on errors.
pub fn toml(text: &str) -> Result<ConfigValue, String> {
    match DeTable::parse(text) {
        Ok(table) => Ok(ConfigValue::Object(table_members(table.get_ref()))),
        Err(error) => Err(match error.span() {
            Some(span) if span.start < text.len() => {
                let (line, column) = position(text, span.start);
                format!("{} (at line {line}, column {column})", error.message())
            }
            _ => format!("{} (at end of document)", error.message()),
        }),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn json_numbers_split_into_ints_and_floats() {
        let value = json("[1, 18446744073709551615, 1.5, 123456789012345678901234567890]").unwrap();
        let ConfigValue::Array(items) = value else {
            panic!("not an array")
        };
        assert_eq!(items[0], ConfigValue::Int(1));
        assert_eq!(items[1], ConfigValue::Int(i128::from(u64::MAX)));
        assert!(matches!(items[2], ConfigValue::Float(_)));
        assert!(matches!(items[3], ConfigValue::Float(_)));
        assert!(json("1e400").is_err());
    }

    #[test]
    fn json_keeps_the_last_duplicate_and_refuses_python_leniency() {
        let value = json("{\"a\":1,\"a\":2}").unwrap();
        assert_eq!(value.get("a"), Some(&ConfigValue::Int(2)));
        assert!(json("NaN").is_err());
        assert!(json("\"\\ud800\"").is_err());
        assert!(json("\u{feff}{}").is_err());
    }

    #[test]
    fn toml_arrays_of_tables_become_arrays_of_objects() {
        let text = "[[mcp_servers]]\nname = \"harflow\"\nargs = [\"a\", 2]\n";
        let value = toml(text).unwrap();
        let ConfigValue::Array(servers) = value.get("mcp_servers").unwrap() else {
            panic!("not an array")
        };
        assert_eq!(
            servers[0].get("name").and_then(ConfigValue::as_text),
            Some("harflow")
        );
    }

    #[test]
    fn toml_errors_carry_a_position() {
        let message = toml("a = 1\nb\n").unwrap_err();
        assert!(message.ends_with(")"), "{message}");
        assert!(message.contains("(at line 2, column"), "{message}");
    }
}
