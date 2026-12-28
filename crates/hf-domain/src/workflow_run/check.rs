//! Ordered field descriptors and shared validation rules.
use super::{RuleFailure, RunReason};
use crate::workflow::{
    document::{Kind, kind_of},
    json::{Json, JsonObject},
};

pub(super) type Check = Result<(), RunReason>;
pub(super) type Fields = &'static [(&'static str, Rule)];

#[derive(Clone, Copy)]
pub(super) enum Rule {
    Text,
    Integer,
    Float,
    Bool,
    Null,
    List,
    Dict,
    Kinds(&'static [Rule]),
    Counter,
    Positive,
    Identifier,
    Digest,
    Nullable(&'static Rule),
    Array(&'static Rule),
    Map(&'static Rule),
    Object(Fields),
    Custom(fn(&Json, &str) -> Check),
    Unsupported,
}

pub(super) fn field(path: &str, key: &str) -> String {
    let mut result = path.to_string();
    result.push('.');
    result.push_str(key);
    result
}

pub(super) fn index(path: &str, number: usize) -> String {
    let mut result = path.to_string();
    result.push('[');
    result.push_str(&number.to_string());
    result.push(']');
    result
}

pub(super) fn malformed(path: &str, rule: RuleFailure) -> RunReason {
    RunReason::Malformed {
        path: path.to_string(),
        rule,
    }
}

pub(super) fn unsupported(path: &str) -> RunReason {
    RunReason::Unsupported {
        path: path.to_string(),
    }
}

pub(super) fn require(ok: bool, reason: impl FnOnce() -> RunReason) -> Check {
    if ok { Ok(()) } else { Err(reason()) }
}

pub(super) fn object<'a>(value: &'a Json, path: &str) -> Result<&'a JsonObject, RunReason> {
    value
        .as_object()
        .ok_or_else(|| malformed(path, RuleFailure::Object))
}

pub(super) fn fields(value: &JsonObject, table: Fields, path: &str) -> Check {
    for (key, rule) in table {
        if let Some(item) = value.get(key) {
            rule.check(item, &field(path, key))?;
        }
    }
    Ok(())
}

pub(super) fn shape<'a>(
    value: &'a Json,
    table: Fields,
    path: &str,
) -> Result<&'a JsonObject, RunReason> {
    let map = object(value, path)?;
    fields(map, table, path)?;
    Ok(map)
}

pub(super) fn missing(
    value: &JsonObject,
    keys: impl Iterator<Item = &'static str>,
    path: &str,
) -> Check {
    let mut fields: Vec<_> = keys.filter(|key| !value.contains_key(key)).collect();
    if fields.is_empty() {
        return Ok(());
    }
    fields.sort_unstable();
    Err(RunReason::Missing {
        path: path.to_string(),
        fields,
    })
}

pub(super) fn exact(value: &JsonObject, keys: &[&str]) -> bool {
    value.len() == keys.len() && keys.iter().all(|key| value.contains_key(key))
}

pub(super) fn identifier(value: &str) -> Check {
    let mut bytes = value.bytes();
    require(
        value.len() <= 100
            && bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)),
        || RunReason::InvalidIdentifier,
    )
}

pub(super) fn digest(value: &Json) -> bool {
    value
        .as_str()
        .and_then(|text| text.strip_prefix("sha256:"))
        .is_some_and(|tail| {
            tail.len() == 64
                && tail
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

pub(super) fn counter(value: Option<&Json>) -> bool {
    value
        .and_then(Json::as_int)
        .is_some_and(|number| !number.is_negative())
}

impl Rule {
    fn is_kind(self, value: &Json) -> bool {
        match self {
            Self::Text => kind_of(value) == Kind::Str,
            Self::Integer => kind_of(value) == Kind::Int,
            Self::Float => kind_of(value) == Kind::Float,
            Self::Bool => kind_of(value) == Kind::Bool,
            Self::Null => kind_of(value) == Kind::Null,
            Self::List => kind_of(value) == Kind::List,
            Self::Dict => kind_of(value) == Kind::Dict,
            Self::Kinds(kinds) => kinds.iter().any(|kind| kind.is_kind(value)),
            _ => false,
        }
    }

    pub(super) fn check(self, value: &Json, path: &str) -> Check {
        match self {
            Self::Object(table) => shape(value, table, path).map(|_| ()),
            Self::Custom(check) => check(value, path),
            Self::Unsupported => Err(unsupported(path)),
            Self::Identifier => identifier(value.as_str().unwrap_or_default()),
            Self::Digest => require(digest(value), || malformed(path, RuleFailure::Digest)),
            Self::Counter | Self::Positive => {
                require(counter(Some(value)), || {
                    malformed(path, RuleFailure::Counter)
                })?;
                require(
                    if let Self::Positive = self {
                        value.as_int().is_some_and(|n| !n.is_zero())
                    } else {
                        true
                    },
                    || malformed(path, RuleFailure::Positive),
                )
            }
            Self::Nullable(rule) if !value.is_null() => rule.check(value, path),
            Self::Nullable(_) => Ok(()),
            Self::Array(rule) => {
                let items = value
                    .as_array()
                    .ok_or_else(|| malformed(path, RuleFailure::Array))?;
                for (at, item) in items.iter().enumerate() {
                    rule.check(item, &index(path, at))?;
                }
                Ok(())
            }
            Self::Map(rule) => {
                for (key, item) in object(value, path)?.iter() {
                    rule.check(item, &field(path, key))?;
                }
                Ok(())
            }
            kind => require(kind.is_kind(value), || malformed(path, RuleFailure::Kind)),
        }
    }
}
