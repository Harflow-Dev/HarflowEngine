//! Claude permission-denial classification from the texts measured on Claude Code 2.1.310.
//! Evidence: HarflowMCP 3ce4b9d backends/claude_denials.py:14-101. A denial is classified only when a
//! result event names its `tool_use_id`; tool-result text is evidence for the reason, never for existence.
use hf_domain::text::py_is_whitespace;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Versions whose denial texts were measured (Python `claude_qualification.MEASURED`).
pub const MEASURED_DENIAL_VERSIONS: [&str; 2] = ["2.1.310", "2.1.312"];
const BASH_APPROVAL: &str =
    "Claude requested permissions to use Bash, but you haven't granted it yet.";
const LEGACY_MARKERS: [&str; 2] = [
    "this command requires approval",
    "contains brace with quote character",
];

const REMEDIES: [(&str, &str); 9] = [
    (
        "deny_rule",
        "A deny rule refused this. It may come from Harflow's access level, user or project settings, or managed policy. Allow rules and `allowed_commands` cannot override it. The refusal does not identify its source or rule.",
    ),
    (
        "approval_required",
        "A matching allow rule or caller approval may help, but inherited ask or deny rules can remain authoritative; `allowed_commands` does not necessarily override them. The refusal does not identify its source or rule.",
    ),
    (
        "chained_command",
        "Run each part as a separate command. Each part needs its own permission.",
    ),
    (
        "unverifiable_command",
        "Avoid command substitution, or run the inner command separately.",
    ),
    (
        "path_safety",
        "A built-in path check. Allow rules cannot satisfy it. Use caller approvals (Read, on qualified versions) or rename the path.",
    ),
    (
        "outside_working_directory",
        "Work inside the repository, or on a qualified version start the task with caller_approvals and caller_write_approvals so a caller can approve an out-of-repo Write or Edit one exact action at a time.",
    ),
    ("caller_rejected", "The caller rejected this action."),
    (
        "harflow_policy_rejected",
        "Harflow's own policy refused this action; the stated reason names the policy.",
    ),
    (
        "unclassified",
        "Inspect the refusal text. No remedy is inferred.",
    ),
];
fn remedy(category: &str) -> &'static str {
    REMEDIES
        .iter()
        .find(|(c, _)| *c == category)
        .map_or("", |(_, r)| r)
}
/// `re.fullmatch(prefix + "(.+)" + suffix, text, DOTALL)`: the middle, when non-empty.
fn between<'a>(text: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let middle = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
    (!middle.is_empty()).then_some(middle)
}
fn deny_rule(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("Permission to use ")?;
    let token = rest.find(py_is_whitespace).unwrap_or(rest.len());
    if token == 0 {
        return None;
    }
    between(&rest[token..], " with command ", " has been denied.")
}
fn policy_reason(text: &str) -> Option<&str> {
    let reason = text.strip_prefix("Harflow refused this action: ")?;
    let mut chars = reason.chars();
    let head = chars.next()?;
    (head.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
    .then_some(reason)
}
/// The category an exact measured text belongs to, plus any captured detail.
pub fn match_text(text: &str) -> Option<(&'static str, Option<&str>)> {
    if let Some(command) = deny_rule(text) {
        return Some(("deny_rule", Some(command)));
    }
    if text == "This command requires approval" || text == BASH_APPROVAL {
        return Some(("approval_required", None));
    }
    if let Some(part) = text.strip_prefix(
        "This Bash command contains multiple operations. The following part requires approval: ",
    ) && !part.is_empty()
    {
        return Some(("chained_command", Some(part)));
    }
    if text == "A nested command in this command can't be checked before it runs" {
        return Some(("unverifiable_command", None));
    }
    if let Some(path) = between(
        text,
        "Claude requested permissions to read from ",
        ", which contains a suspicious Windows path pattern that requires manual approval.",
    ) {
        return Some(("path_safety", Some(path)));
    }
    if let Some(path) = between(
        text,
        "Claude requested permissions to write to ",
        ", but you haven't granted it yet.",
    ) {
        return Some(("outside_working_directory", Some(path)));
    }
    if text == "Caller rejected this exact action" {
        return Some(("caller_rejected", None));
    }
    policy_reason(text).map(|r| ("harflow_policy_rejected", Some(r)))
}
pub fn is_refusal(text: &str) -> bool {
    let lower = text.to_lowercase();
    match_text(text).is_some() || LEGACY_MARKERS.iter().any(|m| lower.contains(m))
}
/// What the decoder remembers about tool use and refusal texts.
#[derive(Clone, Debug, Default)]
pub struct DenialEvidence {
    pub tool_inputs: BTreeMap<String, (Value, Value)>,
    pub error_text: BTreeMap<String, String>,
    pub result_ids: BTreeSet<String>,
    pub version: Option<String>,
}
fn unclassified(reason: &str, version: Option<&str>) -> Map<String, Value> {
    let mut basis = json!({"reason": reason});
    if let Some(v) = version {
        basis["claude_code_version"] = json!(v);
    }
    let mut out = Map::new();
    out.insert("denial_category".into(), json!("unclassified"));
    out.insert("denial_remedy".into(), json!(remedy("unclassified")));
    out.insert("classification_basis".into(), basis);
    out
}
fn denied_by_harflow(
    denial: &Map<String, Value>,
    ev: &DenialEvidence,
    deny_prefixes: &[&str],
) -> bool {
    if denial.get("source").and_then(Value::as_str) == Some("harness_tool_refusal") {
        let current = denial
            .get("tool_use_id")
            .and_then(Value::as_str)
            .and_then(|id| ev.tool_inputs.get(id));
        if !current.is_some_and(|(name, input)| {
            denial.get("tool_name") == Some(name) && denial.get("tool_input") == Some(input)
        }) {
            return false;
        }
    }
    if denial
        .get("tool_input")
        .is_some_and(|i| i["__harflow_incomplete"] == true)
    {
        return false;
    }
    let command = denial
        .get("tool_input")
        .and_then(|i| i.get("command"))
        .and_then(Value::as_str);
    denial.get("tool_name").and_then(Value::as_str) == Some("Bash")
        && command.is_some_and(|c| {
            deny_prefixes
                .iter()
                .any(|p| c == *p || c.strip_prefix(p).is_some_and(|r| r.starts_with(' ')))
        })
}
fn classify_one(
    denial: &Map<String, Value>,
    ev: &DenialEvidence,
    prefixes: &[&str],
) -> Map<String, Value> {
    let Some(version) = ev.version.as_deref() else {
        return unclassified("unknown_version", None);
    };
    if !MEASURED_DENIAL_VERSIONS.contains(&version) {
        return unclassified("unmeasured_version", Some(version));
    }
    let id = denial.get("tool_use_id").and_then(Value::as_str);
    let Some(id) = id.filter(|i| ev.result_ids.contains(*i)) else {
        return unclassified("stream_only", Some(version));
    };
    let Some(text) = ev.error_text.get(id) else {
        return unclassified("no_refusal_text", Some(version));
    };
    if text == BASH_APPROVAL && version != "2.1.310" {
        return unclassified("unmeasured_text_version", Some(version));
    }
    let Some((category, detail)) = match_text(text) else {
        return unclassified("unrecognized_text", Some(version));
    };
    let mut out = Map::new();
    out.insert("denial_category".into(), json!(category));
    out.insert("denial_remedy".into(), json!(remedy(category)));
    out.insert(
        "classification_basis".into(),
        json!({"claude_code_version": version, "evidence": "result_event_and_tool_result_text"}),
    );
    match (category, detail) {
        ("chained_command", Some(d)) => out.insert("part".into(), json!(d)),
        ("harflow_policy_rejected", Some(d)) => out.insert("policy_reason".into(), json!(d)),
        _ => None,
    };
    if category == "deny_rule" && denied_by_harflow(denial, ev, prefixes) {
        out.insert("harflow_access_deny".into(), json!(true));
    }
    out
}
/// `claude_denials.classify`: each dict denial gains its classification; other entries pass through.
pub fn classify(denials: &[Value], ev: &DenialEvidence, deny_prefixes: &[&str]) -> Vec<Value> {
    denials
        .iter()
        .map(|d| match d {
            Value::Object(fields) => {
                let mut merged = fields.clone();
                // This derived attribution is authoritative only when the classifier proves it.
                merged.remove("harflow_access_deny");
                merged.extend(classify_one(fields, ev, deny_prefixes));
                Value::Object(merged)
            }
            other => other.clone(),
        })
        .collect()
}
/// Distinct categories in first-seen order (`base.classified_denials`).
pub fn categories(classified: &[Value]) -> Vec<String> {
    let mut seen = Vec::new();
    for d in classified {
        if let Some(c) = d.get("denial_category").and_then(Value::as_str)
            && !seen.iter().any(|s| s == c)
        {
            seen.push(c.to_owned());
        }
    }
    seen
}

/// Internal fallback; its provenance is supplied only by the decoder, never a vendor field.
pub(super) fn evidence_limit_summary() -> Value {
    let mut out = unclassified("denial_evidence_limit", None);
    out.insert("reason".into(), json!("denial_evidence_limit"));
    Value::Object(out)
}

/// Result-only display classification; no refusal text or policy attribution is evaluated.
pub(crate) fn result_only_unclassified(version: Option<&str>) -> Map<String, Value> {
    let reason = match version {
        None => "unknown_version",
        Some(v) if MEASURED_DENIAL_VERSIONS.contains(&v) => "denial_evidence_limit",
        Some(_) => "unmeasured_version",
    };
    unclassified(reason, version)
}
