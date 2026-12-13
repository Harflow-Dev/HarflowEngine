//! How each harness's decoded configuration reads as sorted, de-duplicated `server/tool`
//! entries, with Python's type-error wording when the configuration is shaped wrongly.
use super::{
    backend::Backend,
    entry_name::{entry_ok, server_ok, tool_ok},
    pytype::{Source, items, iterate, member, type_name},
};
use crate::setup::value::ConfigValue;
use std::{cmp::Reverse, collections::BTreeSet};

pub fn entries(backend: Backend, data: &ConfigValue) -> Result<Vec<String>, String> {
    let found = match backend {
        Backend::Codex => codex(data)?,
        Backend::Claude => permission_list(data, claude_rule)?,
        Backend::Antigravity => permission_list(data, antigravity_rule)?,
        Backend::Vibe => vibe(data)?,
        Backend::Opencode => opencode(data)?,
        Backend::Cursor => BTreeSet::new(),
    };
    Ok(found.into_iter().collect())
}

fn text_is(value: Option<&ConfigValue>, wanted: &str) -> bool {
    value.and_then(ConfigValue::as_text) == Some(wanted)
}

fn codex(data: &ConfigValue) -> Result<BTreeSet<String>, String> {
    let toml = Source::Toml;
    let mut found = BTreeSet::new();
    let Some(servers) = member(data, toml, "mcp_servers")? else {
        return Ok(found);
    };
    for (server, policy) in items(servers, toml)? {
        if text_is(
            member(policy, toml, "default_tools_approval_mode")?,
            "approve",
        ) {
            found.insert([server, "/*"].concat());
        }
        let Some(tools) = member(policy, toml, "tools")? else {
            continue;
        };
        for (tool, rule) in items(tools, toml)? {
            if text_is(member(rule, toml, "approval_mode")?, "approve") {
                found.insert([server, "/", tool].concat());
            }
        }
    }
    Ok(found)
}

/// The rule's entry, when it names one.
type RuleFn = fn(&ConfigValue) -> Result<Option<String>, String>;

fn permission_list(data: &ConfigValue, rule: RuleFn) -> Result<BTreeSet<String>, String> {
    let json = Source::Json;
    let mut found = BTreeSet::new();
    let Some(permissions) = member(data, json, "permissions")? else {
        return Ok(found);
    };
    let Some(allow) = member(permissions, json, "allow")? else {
        return Ok(found);
    };
    for value in iterate(allow, json)? {
        found.extend(rule(&value)?);
    }
    Ok(found)
}

fn expected_text(value: &ConfigValue) -> String {
    let name = type_name(value, Source::Json);
    ["expected string or bytes-like object, got '", name, "'"].concat()
}

fn claude_rule(value: &ConfigValue) -> Result<Option<String>, String> {
    let rule = match value {
        ConfigValue::Text(text) => text,
        ConfigValue::Array(_) => return Err(expected_text(value)),
        ConfigValue::Object(_) => return Err("unhashable type: 'slice'".to_owned()),
        other => {
            let name = type_name(other, Source::Json);
            return Err(["'", name, "' object is not subscriptable"].concat());
        }
    };
    let body: String = rule.chars().skip(5).collect();
    if let Some(name) = rule.strip_prefix("mcp__")
        && !body.contains("__")
        && server_ok(name)
    {
        return Ok(Some([name, "/*"].concat()));
    }
    Ok(split_claude(rule))
}

/// `mcp__([A-Za-z0-9_-]+)__([A-Za-z0-9_.-]+|\*)` over the whole text; the server is greedy, so the
/// last `__` that leaves a valid tool wins.
fn split_claude(rule: &str) -> Option<String> {
    let body = rule.strip_prefix("mcp__")?;
    let mut at = body.len();
    while let Some(found) = body[..at].rfind("__") {
        let (server, tool) = (&body[..found], &body[found + 2..]);
        if server_ok(server) && tool_ok(tool) {
            return Some([server, "/", tool].concat());
        }
        at = found + 1;
    }
    None
}

fn antigravity_rule(value: &ConfigValue) -> Result<Option<String>, String> {
    let ConfigValue::Text(rule) = value else {
        return Err(expected_text(value));
    };
    let inner = rule.strip_prefix("mcp(").and_then(|r| r.strip_suffix(')'));
    Ok(inner.filter(|entry| entry_ok(entry)).map(str::to_owned))
}

/// A server name as Python's loop meets it: text, or a container that has a length but fails
/// (or, when empty, is skipped) only if the search reaches it.
enum Name {
    Text(String),
    Held { len: usize, reached: String },
}

impl Name {
    fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.chars().count(),
            Self::Held { len, .. } => *len,
        }
    }
}

/// `sorted(names, key=len)` needs every name's length, so a scalar fails here, at once.
fn name_of(value: &ConfigValue, source: Source) -> Result<Name, String> {
    let kind = type_name(value, source);
    match value {
        ConfigValue::Text(text) => Ok(Name::Text(text.clone())),
        ConfigValue::Array(items) => {
            let reached = match source {
                Source::Json => "can only concatenate list (not \"str\") to list".to_owned(),
                Source::Toml => {
                    "startswith first arg must be str or a tuple of str, not list".to_owned()
                }
            };
            Ok(Name::Held {
                len: items.len(),
                reached,
            })
        }
        ConfigValue::Object(map) => Ok(Name::Held {
            len: map.len(),
            reached: ["unsupported operand type(s) for +: '", kind, "' and 'str'"].concat(),
        }),
        _ => Err(["object of type '", kind, "' has no len()"].concat()),
    }
}

/// The names longest first (by length, ties in the given order).
fn longest_first(mut names: Vec<Name>) -> Vec<Name> {
    names.sort_by_key(|name| Reverse(name.len()));
    names
}

/// The entry for a native tool name: the first server, longest first, that prefixes it. The
/// search stops there whether or not the result is a valid entry. With `skip_empty` a falsy name
/// is passed over (vibe); a container that is reached otherwise fails as Python's `+` does.
fn prefixed(native: &str, servers: &[Name], skip_empty: bool) -> Result<Option<String>, String> {
    for name in servers {
        match name {
            Name::Text(server) => {
                if skip_empty && server.is_empty() {
                    continue;
                }
                if native.starts_with(&[server.as_str(), "_"].concat()) {
                    let entry = [server.as_str(), "/", &native[server.len() + 1..]].concat();
                    return Ok(entry_ok(&entry).then_some(entry));
                }
            }
            Name::Held { len, reached } => {
                if skip_empty && *len == 0 {
                    continue;
                }
                return Err(reached.clone());
            }
        }
    }
    Ok(None)
}

fn vibe(data: &ConfigValue) -> Result<BTreeSet<String>, String> {
    let toml = Source::Toml;
    let mut found = BTreeSet::new();
    let Some(tools) = member(data, toml, "tools")? else {
        return Ok(found);
    };
    for (native, policy) in items(tools, toml)? {
        if !text_is(member(policy, toml, "permission")?, "always") {
            continue;
        }
        let mut names = Vec::new();
        if let Some(servers) = member(data, toml, "mcp_servers")? {
            // Iterating a table or text yields plain `str` elements, not tomlkit items.
            let element = if let ConfigValue::Array(_) = servers {
                toml
            } else {
                Source::Json
            };
            for server in iterate(servers, toml)? {
                let name = match member(&server, element, "name")? {
                    Some(value) => name_of(value, toml)?,
                    None => Name::Text(String::new()),
                };
                names.push(name);
            }
        }
        found.extend(prefixed(native, &longest_first(names), true)?);
    }
    Ok(found)
}

fn opencode(data: &ConfigValue) -> Result<BTreeSet<String>, String> {
    let json = Source::Json;
    let mut found = BTreeSet::new();
    let Some(permission) = member(data, json, "permission")? else {
        return Ok(found);
    };
    for (native, mode) in items(permission, json)? {
        if !text_is(Some(mode), "allow") {
            continue;
        }
        let mut names = Vec::new();
        if let Some(servers) = member(data, json, "mcp")? {
            for server in iterate(servers, json)? {
                names.push(name_of(&server, json)?);
            }
        }
        found.extend(prefixed(native, &longest_first(names), false)?);
    }
    Ok(found)
}
