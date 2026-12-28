//! Refusal identity, merging and classification from HarflowMCP backends/vibe_denials.py and vibe.py.
use super::nonempty;
use crate::{
    py_json::{py_dumps, py_truthy},
    stream_events::truncate_head,
    stream_line::STREAM_IDENTIFIER_BYTES,
};
use hf_domain::stream_observation::{Denial, JsonText};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

const MAX_RECORDS: usize = 1024;
const MAX_PUBLISHED: usize = 64;
const BODY_BYTES: usize = 512 << 10;
const ACTION_KEYS: [&str; 3] = ["tool", "command", "tool_input"];

#[derive(Default)]
pub(super) struct Denials {
    identities: HashMap<String, Record>,
    records: usize,
    full_bytes: usize,
}

struct Record {
    evidence: Evidence,
    published: Option<usize>,
}

#[derive(Default)]
struct Evidence {
    action: [Option<u64>; 3],
    denied: bool,
    text: Option<TextKind>,
    permissions_valid: Option<bool>,
}

#[derive(Clone, Copy)]
enum TextKind {
    Policy,
    Callback,
    DenyRule,
    Other,
}

impl Denials {
    pub(super) fn record(&mut self, event: &Value, published: &mut Vec<Denial>) -> bool {
        let mut body = body(event);
        let id = identity(event).filter(|id| id.len() <= STREAM_IDENTIFIER_BYTES);
        let mut evidence = Evidence::read(&body);
        if let Some(existing) = id.and_then(|id| self.identities.get_mut(id)) {
            if !existing.evidence.conflicts(&evidence) {
                existing.evidence.merge(evidence);
                if let Some(index) = existing.published
                    && let Some(denial) = published.get_mut(index)
                {
                    update_body(denial, body, &existing.evidence, &mut self.full_bytes);
                }
                return false;
            }
            for key in ["error_code", "refusal_text", "required_permissions"] {
                body.remove(key);
            }
            evidence.denied = false;
            evidence.text = None;
            evidence.permissions_valid = None;
        }

        let index = (published.len() < MAX_PUBLISHED).then(|| {
            let index = published.len();
            if body.is_empty() {
                body.insert("kind".into(), json!("approval"));
            }
            published.push(render(body, &evidence, &mut self.full_bytes));
            index
        });
        if let Some(id) = id
            && (self.records < MAX_RECORDS || self.identities.contains_key(id))
        {
            self.identities.insert(
                id.to_owned(),
                Record {
                    evidence,
                    published: index,
                },
            );
        }
        self.records = self.records.saturating_add(1);
        true
    }
}

fn update_body(
    denial: &mut Denial,
    incoming: Map<String, Value>,
    evidence: &Evidence,
    bytes: &mut usize,
) {
    let Ok(mut body) = serde_json::from_str::<Map<String, Value>>(&denial.body.0) else {
        return;
    };
    if body.get("truncated") != Some(&Value::Bool(true)) {
        *bytes -= denial.body.0.len();
    }
    for (key, value) in incoming {
        body.entry(key).or_insert(value);
    }
    *denial = render(body, evidence, bytes);
}

fn render(mut body: Map<String, Value>, evidence: &Evidence, bytes: &mut usize) -> Denial {
    let (category, remedy, basis) = evidence.classification();
    body.insert("denial_category".into(), json!(category));
    body.insert("denial_remedy".into(), json!(remedy));
    body.insert("classification_basis".into(), basis);
    let mut text = if body.contains_key("truncated") {
        String::new()
    } else {
        Value::Object(body.clone()).to_string()
    };
    if text.is_empty() || text.len() > BODY_BYTES - *bytes {
        for key in [
            "command",
            "tool_input",
            "required_permissions",
            "refusal_text",
        ] {
            body.remove(key);
        }
        for key in ["tool", "title"] {
            if let Some(Value::String(text)) = body.get_mut(key) {
                *text = truncate_head(text, 1024);
            }
        }
        body.insert("truncated".into(), Value::Bool(true));
        text = Value::Object(body).to_string();
    } else {
        *bytes += text.len();
    }
    Denial {
        tool_use_id: None,
        body: JsonText(text),
    }
}

pub(super) fn effect_error(event: &Value) -> Option<&Value> {
    let state = &event["state"];
    let error = &state["error"];
    (event["type"] == "effect" && state["status"] == "failed" && error["code"] == "tool_denied")
        .then_some(error)
}

fn identity(event: &Value) -> Option<&str> {
    if event["type"] == "effect" {
        return nonempty(&event["id"]);
    }
    let outer = &event["relatedEntryId"];
    let inner = &event["detail"]["relatedEntryId"];
    if py_truthy(outer) {
        if py_truthy(inner) && outer != inner {
            return None;
        }
        nonempty(outer)
    } else {
        nonempty(inner)
    }
}

fn body(event: &Value) -> Map<String, Value> {
    let detail = &event["detail"];
    let callback = event["type"] == "callback";
    let effect = if callback { &detail["effect"] } else { detail };
    let input = &effect["input"];
    let mut body = Map::new();
    for (key, value) in [
        ("tool", &effect["toolName"]),
        ("command", &input["command"]),
        ("title", &event["title"]),
    ] {
        if nonempty(value).is_some() {
            body.insert(key.into(), value.clone());
        }
    }
    if let Some(error) = effect_error(event) {
        body.insert("error_code".into(), json!("tool_denied"));
        if nonempty(&error["message"]).is_some() {
            body.insert("refusal_text".into(), error["message"].clone());
        }
    }
    let permissions = &detail["requiredPermissions"];
    let has_permissions = permissions
        .as_array()
        .is_some_and(|items| !items.is_empty());
    if has_permissions {
        body.insert("required_permissions".into(), permissions.clone());
    }
    if input.is_object() && (!callback || has_permissions) {
        body.insert("tool_input".into(), input.clone());
    }
    body
}

impl Evidence {
    fn read(body: &Map<String, Value>) -> Self {
        Self {
            action: ACTION_KEYS.map(|key| body.get(key).map(fingerprint)),
            denied: body.contains_key("error_code"),
            text: body
                .get("refusal_text")
                .and_then(Value::as_str)
                .map(text_kind),
            permissions_valid: body
                .get("required_permissions")
                .and_then(Value::as_array)
                .map(|items| items.iter().all(valid_permission)),
        }
    }

    fn conflicts(&self, incoming: &Self) -> bool {
        self.action
            .iter()
            .zip(incoming.action)
            .any(|(old, new)| old.is_some() && new.is_some() && *old != new)
    }

    fn merge(&mut self, incoming: Self) {
        for (old, new) in self.action.iter_mut().zip(incoming.action) {
            *old = old.or(new);
        }
        self.denied |= incoming.denied;
        self.text = self.text.or(incoming.text);
        self.permissions_valid = self.permissions_valid.or(incoming.permissions_valid);
    }

    fn classification(&self) -> (&'static str, &'static str, Value) {
        let recognized = if self.denied { self.text } else { None };
        let (category, remedy) = match recognized {
            Some(TextKind::Policy) => ("policy_denied", POLICY_REMEDY),
            Some(TextKind::Callback) => ("approval_required", APPROVAL_REMEDY),
            Some(TextKind::DenyRule) => ("deny_rule", RULE_REMEDY),
            _ if self.text.is_none() && self.permissions_valid == Some(true) => {
                ("approval_required", APPROVAL_REMEDY)
            }
            _ => {
                let reason = if self.denied {
                    "unrecognized_text"
                } else {
                    "insufficient_evidence"
                };
                return (
                    "unclassified",
                    "Inspect the refusal text. No remedy is inferred.",
                    json!({"reason": reason}),
                );
            }
        };
        let evidence = if self.text.is_some() {
            "structured_tool_denied_and_exact_text"
        } else {
            "approval_callback_required_permissions"
        };
        (
            category,
            remedy,
            json!({"evidence": evidence, "measured_versions": ["3.0.3"]}),
        )
    }
}

fn fingerprint(value: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    py_dumps(value, false).hash(&mut hasher);
    hasher.finish()
}

fn valid_permission(value: &Value) -> bool {
    matches!(
        value["scope"].as_str(),
        Some("command_pattern" | "file_pattern" | "outside_directory")
    ) && nonempty(&value["invocationPattern"]).is_some()
        && nonempty(&value["sessionPattern"]).is_some()
}

fn rule_text(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("Command denied: '")
        .and_then(|text| text.strip_suffix(". Do not attempt to run this command."))
    else {
        return false;
    };
    if rest
        .strip_suffix("' is not allowed as a standalone command")
        .is_some_and(|command| !command.is_empty())
    {
        return true;
    }
    let Some(pattern) = rest.strip_suffix('\'') else {
        return false;
    };
    let Some((first, _)) = pattern.char_indices().nth(1) else {
        return false;
    };
    pattern[first..]
        .split_once("' matches denylist pattern '")
        .is_some_and(|(_, pattern)| !pattern.is_empty())
}

fn text_kind(text: &str) -> TextKind {
    match text {
        "Tool execution denied by approval policy" => TextKind::Policy,
        "Tool execution denied by approval callback" => TextKind::Callback,
        text if rule_text(text) => TextKind::DenyRule,
        _ => TextKind::Other,
    }
}

const RULE_REMEDY: &str = "A Vibe command denylist refused this action. Inspect inherited tool configuration. Vibe caller approvals and allowed_commands are unsupported; configure permissions, then start a new resume or continue attempt.";
const POLICY_REMEDY: &str = "The tool was refused by an approval policy. Inspect inherited tool configuration; this evidence does not identify the policy's source. Vibe caller approvals and allowed_commands are unsupported; configure permissions, then start a new resume or continue attempt.";
const APPROVAL_REMEDY: &str = "The tool requested approval which programmatic mode denied. Inspect the required permission and inherited tool configuration. Vibe caller approvals and allowed_commands are unsupported. Configure permissions, then start a new resume or continue attempt.";
