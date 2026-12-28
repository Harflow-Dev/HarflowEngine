//! Qualification of caller, steering and poststart evidence.
use super::check::{
    Check, counter, digest, exact, field, identifier, index, malformed, require, unsupported,
};
use super::{RuleFailure, RunReason};
use crate::workflow::{
    json::{Json, JsonObject},
    text::is_blank,
    tree::text,
};

fn rows<'a>(map: &'a JsonObject, key: &str) -> impl Iterator<Item = &'a JsonObject> {
    map.get(key)
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_object)
}

pub(super) fn child_receipts(run: &JsonObject, run_id: &str) -> Check {
    let root = run
        .get("parent_link")
        .and_then(Json::as_object)
        .map(|parent| text(parent, "root_workflow_run_id"))
        .filter(|id| !id.is_empty())
        .unwrap_or(run_id);
    for (family, digest_key, action) in [
        ("steering_hold_receipts", "target_digest", false),
        ("steering_action_receipts", "command_digest", true),
    ] {
        let Some(map) = run.get(family).and_then(Json::as_object) else {
            continue;
        };
        for (id, value) in map.iter() {
            let receipt = value.as_object().ok_or(RunReason::ChildReceipt)?;
            let keys = ["root_workflow_run_id", "turn_id", digest_key, "state"];
            require(
                exact(receipt, &keys[..if action { 4 } else { 3 }])
                    && text(receipt, "turn_id") == id
                    && text(receipt, "root_workflow_run_id") == root
                    && receipt.get(digest_key).is_some_and(digest)
                    && (!action || text(receipt, "state") == "applied"),
                || RunReason::ChildReceipt,
            )?;
        }
    }
    Ok(())
}

fn resource_marker(map: &JsonObject, path: &str) -> Check {
    if map
        .get("resource_attempt")
        .and_then(Json::as_object)
        .is_some_and(|resource| resource.contains_key("poststart_grant_generation"))
    {
        return Err(unsupported(&field(
            path,
            "resource_attempt.poststart_grant_generation",
        )));
    }
    Ok(())
}

pub(super) fn poststart(run: &JsonObject) -> Check {
    if run.contains_key("poststart") {
        return Err(unsupported("run.poststart"));
    }
    for (at, activation) in rows(run, "activations").enumerate() {
        let path = index("run.activations", at);
        if let Some(key) = activation.keys().find(|key| key.starts_with("poststart_")) {
            return Err(unsupported(&field(&path, key)));
        }
        for (pos, task) in rows(activation, "tasks").enumerate() {
            let task_path = index(&field(&path, "tasks"), pos);
            if text(task, "dispatch_stage").starts_with("poststart_") {
                return Err(unsupported(&field(&task_path, "dispatch_stage")));
            }
            if let Some(key) = task.keys().find(|key| key.starts_with("poststart_")) {
                return Err(unsupported(&field(&task_path, key)));
            }
        }
        resource_marker(activation, &path)?;
        for (pos, task) in rows(activation, "tasks").enumerate() {
            resource_marker(task, &index(&field(&path, "tasks"), pos))?;
        }
    }
    Ok(())
}

pub(super) fn steering(run: &JsonObject, value: &Json) -> Check {
    let fail = || RunReason::Steering("schema");
    let ledger = value.as_object().ok_or_else(fail)?;
    let keys = [
        "schema_version",
        "control_revision",
        "checkpoint_revision",
        "sequence",
        "episodes",
        "requests",
        "turns",
        "commits",
        "history",
        "owner",
    ];
    if let Some(extension) = ledger.keys().find(|k| !keys.contains(k)) {
        return Err(unsupported(&field("run.steering", extension)));
    }
    let schema = ledger.get("schema_version");
    if schema.and_then(Json::as_int).and_then(|n| n.to_i64()) == Some(2) {
        return Err(unsupported("run.steering"));
    }
    require(
        exact(ledger, &keys) && schema.and_then(Json::as_int).and_then(|n| n.to_i64()) == Some(1),
        fail,
    )?;
    require(counter(run.get("interaction_epoch")), || {
        RunReason::Steering("interaction_epoch")
    })?;
    require(
        ["caller", "monitor"].contains(&text(ledger, "owner")),
        || RunReason::Steering("owner"),
    )?;
    for key in ["control_revision", "checkpoint_revision", "sequence"] {
        require(counter(ledger.get(key)), || RunReason::Steering(key))?;
    }
    for (key, limit) in [
        ("episodes", 32),
        ("turns", 32),
        ("commits", 32),
        ("history", 512),
    ] {
        let items = ledger
            .get(key)
            .and_then(Json::as_array)
            .ok_or(RunReason::Steering(key))?;
        require(
            items.len() <= limit && items.iter().all(|item| item.as_object().is_some()),
            || RunReason::Steering(key),
        )?;
    }
    let requests = ledger
        .get("requests")
        .and_then(Json::as_object)
        .ok_or(RunReason::Steering("requests"))?;
    require(requests.len() <= 256, || RunReason::Steering("requests"))?;
    for key in ["episodes", "turns", "requests", "commits", "history"] {
        match ledger.get(key) {
            Some(Json::Array(items)) if !items.is_empty() => {
                return Err(unsupported(&index(&field("run.steering", key), 0)));
            }
            Some(Json::Object(items)) if !items.is_empty() => {
                if let Some(id) = items.keys().next() {
                    return Err(unsupported(&field(&field("run.steering", key), id)));
                }
            }
            _ => {}
        }
    }
    require(
        ledger
            .get("sequence")
            .and_then(Json::as_int)
            .is_some_and(|n| n.is_zero()),
        || RunReason::Steering("history tail"),
    )
}

pub(super) fn caller(value: &Json) -> Check {
    let path = "interaction_caller";
    let fail = || malformed(path, RuleFailure::Kind);
    let map = value.as_object().ok_or_else(fail)?;
    let kind = text(map, "kind");
    let keys = ["kind", "identity", "task_id", "session_id"];
    require(
        ["managed_task", "external_parent", "unknown"].contains(&kind)
            && exact(map, &keys[..if kind == "managed_task" { 4 } else { 2 }]),
        fail,
    )?;
    if kind == "managed_task" {
        identifier(text(map, "task_id"))?;
        require(
            map.get("session_id")
                .is_some_and(|s| s.is_null() || s.as_str().is_some_and(|t| !t.is_empty())),
            || malformed("interaction_caller.session_id", RuleFailure::Kind),
        )?;
    }
    if kind == "unknown" {
        return require(map.get("identity").is_some_and(Json::is_null), fail);
    }
    let fail_identity = || malformed("interaction_caller.identity", RuleFailure::Kind);
    let identity = map
        .get("identity")
        .and_then(Json::as_object)
        .ok_or_else(fail_identity)?;
    require(
        exact(identity, &["pid", "start_time", "markers"])
            && identity
                .get("pid")
                .and_then(Json::as_int)
                .is_some_and(|n| !n.is_negative() && !["0", "1"].contains(&n.digits()))
            && !is_blank(text(identity, "start_time"))
            && identity
                .get("markers")
                .and_then(Json::as_array)
                .is_some_and(|markers| {
                    markers
                        .iter()
                        .all(|marker| marker.as_str().is_some_and(|s| !s.is_empty()))
                }),
        fail_identity,
    )
}

pub(super) fn diagnostic_date(stamp: &str) -> Check {
    let component = |start, end| {
        stamp
            .get(start..end)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0)
    };
    let year = component(0, 4);
    let month = component(5, 7);
    let day = component(8, 10);
    let mut midnight = stamp[..10].to_string();
    midnight.push_str("T00:00:00Z");
    let detail = if year == 0 {
        "year 0 is out of range"
    } else if !(1..=12).contains(&month) {
        "month must be in 1..12"
    } else if day == 0 || crate::ctl::iso_parse::aware_micros(&midnight).is_none() {
        "day is out of range for month"
    } else if component(11, 13) > 23 {
        "hour must be in 0..23"
    } else if component(14, 16) > 59 {
        "minute must be in 0..59"
    } else {
        "second must be in 0..59"
    };
    Err(RunReason::DiagnosticDate(detail))
}
