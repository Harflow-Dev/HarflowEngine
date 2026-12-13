//! A decoded configuration value, neutral across JSON, JSONC and TOML.
use crate::ctl::text::py_repr;
use std::collections::BTreeMap;

/// Object members are looked up by name only, so their order is not kept.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Text(String),
    Array(Vec<ConfigValue>),
    Object(BTreeMap<String, ConfigValue>),
}

impl ConfigValue {
    pub fn get(&self, key: &str) -> Option<&ConfigValue> {
        match self {
            Self::Object(map) => map.get(key),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, ConfigValue>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Python truthiness: `None`, `False`, zero, and empty text or containers are false.
    pub fn is_falsy(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Bool(flag) => !flag,
            Self::Int(number) => *number == 0,
            Self::Float(number) => *number == 0.0,
            Self::Text(text) => text.is_empty(),
            Self::Array(items) => items.is_empty(),
            Self::Object(map) => map.is_empty(),
        }
    }

    /// `str(value)` for the scalars an argument list can hold; `None` for floats and containers.
    pub fn scalar_text(&self) -> Option<String> {
        match self {
            Self::Null => Some("None".to_owned()),
            Self::Bool(true) => Some("True".to_owned()),
            Self::Bool(false) => Some("False".to_owned()),
            Self::Int(number) => Some(number.to_string()),
            Self::Text(text) => Some(text.clone()),
            Self::Float(_) | Self::Array(_) | Self::Object(_) => None,
        }
    }

    /// `str(value)` in general. Floats use Rust's shortest form with a `.0` for whole numbers, which
    /// differs from Python's at exponent boundaries; the one caller prints a transport type that is
    /// almost always text.
    pub fn py_str(&self) -> String {
        match self {
            Self::Float(number) => {
                let text = number.to_string();
                if number.is_finite() && !text.contains('.') {
                    [text, ".0".to_owned()].concat()
                } else {
                    text
                }
            }
            Self::Array(items) => {
                let parts: Vec<String> = items.iter().map(Self::py_repr).collect();
                ["[", &parts.join(", "), "]"].concat()
            }
            Self::Object(map) => {
                let parts: Vec<String> = map
                    .iter()
                    .map(|(key, value)| [py_repr(key), ": ".to_owned(), value.py_repr()].concat())
                    .collect();
                ["{", &parts.join(", "), "}"].concat()
            }
            other => other.scalar_text().unwrap_or_default(),
        }
    }

    fn py_repr(&self) -> String {
        match self {
            Self::Text(text) => py_repr(text),
            other => other.py_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn truthiness_follows_python() {
        assert!(ConfigValue::Null.is_falsy());
        assert!(ConfigValue::Int(0).is_falsy());
        assert!(ConfigValue::Text(String::new()).is_falsy());
        assert!(ConfigValue::Object(BTreeMap::new()).is_falsy());
        assert!(!ConfigValue::Text("x".into()).is_falsy());
        assert!(!ConfigValue::Array(vec![ConfigValue::Null]).is_falsy());
    }

    #[test]
    fn scalar_text_covers_ints_bools_and_null_only() {
        assert_eq!(ConfigValue::Int(1).scalar_text().as_deref(), Some("1"));
        assert_eq!(
            ConfigValue::Bool(true).scalar_text().as_deref(),
            Some("True")
        );
        assert_eq!(ConfigValue::Null.scalar_text().as_deref(), Some("None"));
        assert_eq!(ConfigValue::Float(1.5).scalar_text(), None);
        assert_eq!(ConfigValue::Array(vec![]).scalar_text(), None);
    }

    #[test]
    fn py_str_quotes_nested_text() {
        let value = ConfigValue::Array(vec![
            ConfigValue::Text("a".into()),
            ConfigValue::Bool(false),
        ]);
        assert_eq!(value.py_str(), "['a', False]");
    }
}
