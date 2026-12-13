//! Python's own wording for the type errors a wrongly shaped configuration raises. JSON values
//! carry Python's built-in type names; TOML values carry tomlkit's.
use crate::setup::value::ConfigValue;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Json,
    Toml,
}

pub fn type_name(value: &ConfigValue, source: Source) -> &'static str {
    match (source, value) {
        (Source::Json, ConfigValue::Null) => "NoneType",
        (_, ConfigValue::Bool(_)) => "bool",
        (Source::Json, ConfigValue::Int(_)) => "int",
        (Source::Toml, ConfigValue::Int(_)) => "Integer",
        (Source::Json, ConfigValue::Float(_)) => "float",
        (Source::Toml, ConfigValue::Float(_)) => "Float",
        (Source::Json, ConfigValue::Text(_)) => "str",
        (Source::Toml, ConfigValue::Text(_)) => "String",
        (Source::Json, ConfigValue::Array(_)) => "list",
        (Source::Toml, ConfigValue::Array(_)) => "Array",
        (Source::Json, ConfigValue::Object(_)) => "dict",
        (Source::Toml, ConfigValue::Object(_)) => "Table",
        (Source::Toml, ConfigValue::Null) => "NoneType",
    }
}

fn no_attribute(value: &ConfigValue, source: Source, attribute: &str) -> String {
    let name = type_name(value, source);
    ["'", name, "' object has no attribute '", attribute, "'"].concat()
}

/// `value.get(key)`: the member when `value` is an object. Anything else has no `get`.
pub fn member<'a>(
    value: &'a ConfigValue,
    source: Source,
    key: &str,
) -> Result<Option<&'a ConfigValue>, String> {
    match value {
        ConfigValue::Object(map) => Ok(map.get(key)),
        other => Err(no_attribute(other, source, "get")),
    }
}

/// `value.items()`.
pub fn items(
    value: &ConfigValue,
    source: Source,
) -> Result<&BTreeMap<String, ConfigValue>, String> {
    match value {
        ConfigValue::Object(map) => Ok(map),
        other => Err(no_attribute(other, source, "items")),
    }
}

/// `iter(value)` as a list of values: elements, keys, or characters.
pub fn iterate(value: &ConfigValue, source: Source) -> Result<Vec<ConfigValue>, String> {
    match value {
        ConfigValue::Array(items) => Ok(items.clone()),
        ConfigValue::Object(map) => Ok(map.keys().cloned().map(ConfigValue::Text).collect()),
        ConfigValue::Text(text) => Ok(text
            .chars()
            .map(|c| ConfigValue::Text(c.to_string()))
            .collect()),
        other => Err(["'", type_name(other, source), "' object is not iterable"].concat()),
    }
}
