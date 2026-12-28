//! Checks that extend the ordered field descriptors.
use super::check::{self, Check, Rule, field, malformed, missing, require, shape, unsupported};
use super::shape_context::{ARTIFACT, CONTEXT, CONTEXT_RECEIPT_FIELDS};
use super::shape_dependency::{AUTHORED, AUTHORED_NODE};
use super::shape_dispatch::{CANDIDATE, DISPATCH, IDENTITY, SELECTION, SOURCE, TOKEN};
use super::shape_execution::{ACTIVATION, ATTEMPT, RESOURCE_ATTEMPT};
use super::shape_message::MESSAGE;
use super::shape_result::{DIAGNOSTIC, NODE_RESULT, RESULT};
use super::{RuleFailure, RunReason};
use crate::ctl::iso_parse::aware_micros;
use crate::workflow::{
    document::{self, Kind, kind_of},
    json::{Json, JsonObject},
    observe::{MAX_STORED, is_absolute},
    refusal::DocumentReason,
    tree::text,
};

fn items<'a>(value: &'a JsonObject, key: &str) -> impl Iterator<Item = &'a Json> {
    value
        .get(key)
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
}

pub(super) fn candidate(value: &Json, path: &str) -> Check {
    let map = shape(value, CANDIDATE, path)?;
    require(
        !map.contains_key("conversation_profile")
            || ["native", "shipped-medium35-high"].contains(&text(map, "conversation_profile")),
        || malformed(&field(path, "conversation_profile"), RuleFailure::Kind),
    )?;
    if let Some(paths) = map.get("observe_repos").and_then(Json::as_array) {
        require(
            paths.len() <= MAX_STORED && paths.iter().all(|p| p.as_str().is_some_and(is_absolute)),
            || RunReason::ObserveRepos,
        )?;
    }
    Ok(())
}

pub(super) fn identity(value: &Json, path: &str) -> Check {
    let map = shape(value, IDENTITY, path)?;
    missing(map, ["pid", "start_time", "markers"].into_iter(), path)
}

pub(super) fn selection(value: &Json, path: &str) -> Check {
    let map = shape(value, SELECTION, path)?;
    if let Some(id) = map.get("source_child_workflow_run_id") {
        Rule::Identifier.check(id, path)?;
    }
    Ok(())
}

pub(super) fn source(value: &Json, path: &str) -> Check {
    let map = shape(value, SOURCE, path)?;
    for item in items(map, "path") {
        Rule::Identifier.check(item, path)?;
    }
    Ok(())
}

pub(super) fn dispatch(value: &Json, path: &str) -> Check {
    shape(value, DISPATCH, path).map(|_| ())
}

pub(super) fn token(value: &Json, path: &str) -> Check {
    shape(value, TOKEN, path).map(|_| ())
}

pub(super) fn resource_attempt(value: &Json, path: &str) -> Check {
    let map = shape(value, RESOURCE_ATTEMPT, path)?;
    require(
        ["queued", "granted", "not_started", "attached"].contains(&text(map, "state")),
        || malformed(&field(path, "state"), RuleFailure::Kind),
    )
}

pub(super) fn attempt(value: &Json, path: &str) -> Check {
    let map = shape(value, ATTEMPT, path)?;
    missing(map, ["task_id", "status"].into_iter(), path)?;
    check::identifier(text(map, "task_id"))
}

pub(super) fn activation(value: &Json, path: &str) -> Check {
    let map = shape(value, ACTIVATION, path)?;
    missing(
        map,
        ["id", "node_id", "role", "status", "created_at", "tasks"].into_iter(),
        path,
    )
}

pub(super) fn worker_steering_receipts(value: &Json, path: &str) -> Check {
    let map = value
        .as_object()
        .ok_or_else(|| malformed(path, RuleFailure::ReceiptMap))?;
    for (id, digest) in map.iter() {
        check::identifier(id)?;
        Rule::Digest.check(digest, &field(path, id))?;
    }
    Ok(())
}

pub(super) fn artifact(value: &Json, path: &str) -> Check {
    let map = shape(value, ARTIFACT, path)?;
    for key in ["owner_task_id", "workflow_run_id"] {
        if let Some(id) = map.get(key) {
            Rule::Identifier.check(id, path)?;
        }
    }
    Ok(())
}

pub(super) fn artifact_timestamp(value: &Json, path: &str) -> Check {
    require(
        value.as_int().is_some()
            || kind_of(value) == Kind::Float
            || value
                .as_str()
                .is_some_and(|s| s.contains('T') && aware_micros(s).is_some()),
        || malformed(path, RuleFailure::ArtifactTimestamp),
    )
}

fn definition_candidate(value: &JsonObject) -> Check {
    document::candidate(value).map_err(|reason| match reason {
        DocumentReason::Malformed(path) => malformed(&path, RuleFailure::Kind),
        DocumentReason::MalformedObserveRepos => RunReason::ObserveRepos,
        _ => RunReason::AgentFallback,
    })
}

pub(super) fn authored(value: &Json, path: &str) -> Check {
    let map = value
        .as_object()
        .ok_or_else(|| malformed(path, RuleFailure::Kind))?;
    check::fields(map, AUTHORED, path)?;
    if let Some(candidate) = map.get("orchestrator").and_then(Json::as_object) {
        definition_candidate(candidate)?;
    }
    let node_path = field(path, "node");
    for item in items(map, "nodes").chain(items(map, "on_demand_nodes")) {
        let node = item
            .as_object()
            .ok_or_else(|| malformed(&node_path, RuleFailure::Kind))?;
        check::fields(node, AUTHORED_NODE, &node_path)?;
        if let Some(candidate) = node.get("agent").and_then(Json::as_object) {
            definition_candidate(candidate)?;
        }
    }
    require(
        items(map, "connections").all(|item| item.as_object().is_some()),
        || malformed(&field(path, "connection"), RuleFailure::Kind),
    )
}

pub(super) fn result(value: &Json, path: &str) -> Check {
    let map = shape(value, RESULT, path)?;
    // Task snapshot authority checks run after the complete result descriptor.
    for key in ["git_baseline", "outcome"] {
        if map.get(key).is_some_and(|value| !value.is_null()) {
            return Err(unsupported(&field(path, key)));
        }
    }
    if let Some(owner) = map.get("owner").filter(|value| !value.is_null()) {
        identity(owner, &field(path, "owner"))?;
    }
    if map.get("enforcement").is_some_and(|value| !value.is_null()) {
        return Err(unsupported(&field(path, "enforcement")));
    }
    if items(map, "extra_writable_paths").next().is_some() {
        return Err(unsupported(&field(path, "extra_writable_paths")));
    }
    Ok(())
}

pub(super) fn pending_result(value: &Json, path: &str) -> Check {
    result(value, path)?;
    shape(value, NODE_RESULT, path)?;
    shape(
        value,
        &[
            ("optional_failure", Rule::Text),
            ("failure_evidence", Rule::Custom(result)),
        ],
        path,
    )?;
    Ok(())
}

pub(super) fn message(value: &Json, path: &str) -> Check {
    let map = shape(value, MESSAGE, path)?;
    require(
        !map.contains_key("responder") || ["caller", "monitor"].contains(&text(map, "responder")),
        || RunReason::MessageResponder,
    )?;
    let status = text(map, "status");
    let target = map
        .get("target")
        .and_then(Json::as_object)
        .ok_or(RunReason::MessageShape)?;
    let kind = text(target, "kind");
    require(
        ["id", "seq", "queued_at"]
            .iter()
            .all(|key| map.contains_key(key))
            && [
                "queued",
                "delivering",
                "delivered",
                "undeliverable",
                "cancelled",
            ]
            .contains(&status)
            && ["queue", "now"].contains(&text(map, "delivery"))
            && ["task", "workflow"].contains(&kind),
        || RunReason::MessageShape,
    )?;
    require(
        !["queued", "delivering", "undeliverable"].contains(&status) || map.contains_key("text"),
        || RunReason::MessageText,
    )?;
    require(
        kind != "task"
            || ["task_id", "node_id", "role"]
                .iter()
                .all(|key| target.contains_key(key)),
        || RunReason::MessageTarget,
    )?;
    require(
        status != "delivering"
            || ["execution_id", "delivery_task_id"]
                .iter()
                .all(|key| map.contains_key(key)),
        || RunReason::MessageReservation,
    )
}

fn diagnostic_grammar(value: &str) -> bool {
    let bytes = value.as_bytes();
    let prefix = [4, 2, 2, 2, 2, 2];
    let mut rest = bytes;
    for (width, separator) in prefix.into_iter().zip([b'-', b'-', b'T', b':', b':', 0]) {
        let Some((digits, remainder)) = rest.split_at_checked(width) else {
            return false;
        };
        if !digits.iter().all(u8::is_ascii_digit) {
            return false;
        }
        rest = if separator == 0 {
            remainder
        } else {
            let Some(tail) = remainder.strip_prefix(&[separator]) else {
                return false;
            };
            tail
        };
    }
    if let Some(fraction) = rest.strip_prefix(b".") {
        let digits = fraction
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return false;
        }
        rest = &fraction[digits..];
    }
    if rest == b"Z" {
        return true;
    }
    let [sign, h1, h2, b':', m1, m2] = rest else {
        return false;
    };
    b"+-".contains(sign)
        && h1.is_ascii_digit()
        && h2.is_ascii_digit()
        && (*h1 - b'0') * 10 + (*h2 - b'0') < 24
        && (b'0'..=b'5').contains(m1)
        && m2.is_ascii_digit()
}

pub(super) fn diagnostic(value: &Json, path: &str) -> Check {
    let map = shape(value, DIAGNOSTIC, path)?;
    let fail = || malformed(&field(path, "reset_at"), RuleFailure::Kind);
    match map.get("reset_at") {
        Some(Json::Int(number)) => require(!number.exceeds_float(), fail),
        Some(Json::Str(stamp)) => {
            require(stamp.len() <= 100 && diagnostic_grammar(stamp), fail)?;
            if aware_micros(stamp).is_some() {
                return Ok(());
            }
            super::witnesses::diagnostic_date(stamp)
        }
        _ => Ok(()),
    }
}

pub(super) fn context(value: &Json, path: &str) -> Check {
    let map = shape(value, CONTEXT_RECEIPT_FIELDS, path)?;
    check::fields(map, CONTEXT, path)
}
