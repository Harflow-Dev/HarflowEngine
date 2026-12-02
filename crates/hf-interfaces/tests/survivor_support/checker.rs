//! A port of the HarflowMCP reporting checker (`survivor_report*.py` at 1bc1f15), used to
//! classify vendored specimens and every report the projection generates.
use serde_json::Value;
use std::collections::BTreeSet;

pub type Verdict = Result<String, &'static str>;

const KEYS: [&str; 4] = ["pid", "start_seconds", "start_microseconds", "boot_uuid"];
const REASONS: [&str; 8] = [
    "binding_unavailable",
    "collection_incomplete",
    "collection_truncated",
    "evidence_unavailable",
    "final_scan_not_recorded",
    "refresh_incomplete",
    "root_exited_unattributable",
    "sampling_interval",
];
const TERMINAL: [&str; 4] = ["completed", "failed", "timed_out", "cancelled"];

fn req(ok: bool, reason: &'static str) -> Result<(), &'static str> {
    if ok { Ok(()) } else { Err(reason) }
}
fn int(value: &Value, low: u64, high: u64) -> bool {
    value.as_u64().is_some_and(|n| (low..=high).contains(&n))
}
fn hex(value: &Value, groups: &[usize]) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let parts: Vec<_> = text.split('-').collect();
    parts.len() == groups.len()
        && parts.iter().zip(groups).all(|(part, len)| {
            part.len() == *len && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}
fn token(value: &Value) -> bool {
    hex(value, &[32])
}
fn process(value: &Value) -> bool {
    value.is_object()
        && int(&value["pid"], 2, i32::MAX as u64)
        && int(&value["start_seconds"], 1, u64::MAX)
        && int(&value["start_microseconds"], 0, 999_999)
        && hex(&value["boot_uuid"], &[8, 4, 4, 4, 12])
}
fn same(left: &Value, right: &Value) -> bool {
    KEYS.iter().all(|key| left[*key] == right[*key])
}
fn stamp(value: &Value) -> bool {
    value.is_object() && int(&value["at"], 1, u64::MAX) && int(&value["sequence"], 1, u64::MAX)
}
fn order(left: &Value, right: &Value) -> bool {
    left["at"].as_u64() <= right["at"].as_u64()
        && left["sequence"].as_u64() <= right["sequence"].as_u64()
}
fn observation(value: &Value) -> bool {
    process(&value["identity"])
        && stamp(value)
        && int(&value["ppid"], 1, i32::MAX as u64)
        && value["zombie"].is_boolean()
}

/// Classifies one specimen document: the state it declares, or the checker's reason code.
pub fn evaluate(document: &Value) -> Verdict {
    let (report, status) = locate(document)?;
    let new = report.get("coverage_reasons").is_some();
    req(report.is_object() && stamp(report), "fields")?;
    req(!new || report.get("root").is_some(), "fields")?;
    if new && report["root"].is_null() {
        check_unbound(report)?;
        return Ok("unknown".into());
    }
    req(
        process(&report["root"]) && token(&report["generation"]),
        "fields",
    )?;
    req(
        matches!(report["inventory"].as_str(), Some("partial" | "unknown"))
            && matches!(report["state"].as_str(), Some("present" | "unknown"))
            && report["method"] == "sampled_ancestry"
            && report["atomic"] == false
            && report["truncated"].is_boolean(),
        "coverage",
    )?;
    let (Some(nodes), Some(items)) = (report["nodes"].as_array(), report["items"].as_array())
    else {
        return Err("fields");
    };
    req(nodes.len() <= 33 && items.len() <= 32, "budget")?;
    req(
        report["truncated"] == false || report["inventory"] == "partial",
        "coverage",
    )?;
    for node in nodes {
        let (before, after) = (&node["before"], &node["after"]);
        req(observation(before) && observation(after), "fields")?;
        req(order(before, after) && order(after, report), "freshness")?;
        req(
            same(&before["identity"], &after["identity"])
                && before["zombie"] == false
                && after["zombie"] == false
                && before["identity"]["boot_uuid"] == report["root"]["boot_uuid"],
            "ancestry",
        )?;
    }
    let alive = check_items(report, nodes, items)?;
    req(
        report["state"] == if alive { "present" } else { "unknown" },
        "summary",
    )?;
    if new {
        check_new(report, status)?;
    }
    Ok(report["state"].as_str().unwrap_or_default().into())
}

fn locate(document: &Value) -> Result<(&Value, &Value), &'static str> {
    if document.get("cancel_result").is_none() {
        return Ok((&document["survivors"], &document["status"]));
    }
    let cancel = &document["cancel_result"];
    req(cancel["cascade"].is_object(), "fields")?;
    req(cancel["cascade"].get("survivors").is_none(), "placement")?;
    Ok((&cancel["survivors"], &cancel["status"]))
}

fn check_items(report: &Value, nodes: &[Value], items: &[Value]) -> Result<bool, &'static str> {
    let mut seen = BTreeSet::new();
    let mut alive = false;
    for item in items {
        let name = item["name"].as_str().unwrap_or_default();
        req(
            (1..=64).contains(&name.len())
                && process(&item["identity"])
                && token(&item["generation"]),
            "fields",
        )?;
        req(item["generation"] == report["generation"], "generation")?;
        let print: Vec<_> = KEYS
            .iter()
            .map(|key| item["identity"][*key].to_string())
            .collect();
        req(seen.insert(print), "duplicate_identity")?;
        let chain = item["chain"].as_array().map_or(&[][..], Vec::as_slice);
        let indexes: Vec<usize> = chain
            .iter()
            .filter_map(|n| n.as_u64().and_then(|n| usize::try_from(n).ok()))
            .filter(|n| *n < nodes.len())
            .collect();
        req(
            (2..=8).contains(&chain.len())
                && indexes.len() == chain.len()
                && indexes.iter().collect::<BTreeSet<_>>().len() == chain.len(),
            "ancestry",
        )?;
        let path: Vec<&Value> = indexes.iter().map(|n| &nodes[*n]).collect();
        let last = path[path.len() - 1];
        req(
            same(&path[0]["before"]["identity"], &item["identity"])
                && same(&last["before"]["identity"], &report["root"]),
            "ancestry",
        )?;
        let pids: Vec<_> = path
            .iter()
            .map(|n| n["before"]["identity"]["pid"].clone())
            .collect();
        req(
            pids.iter()
                .map(Value::to_string)
                .collect::<BTreeSet<_>>()
                .len()
                == pids.len(),
            "ancestry",
        )?;
        for (index, node) in path.iter().enumerate() {
            if index + 1 < path.len() {
                req(
                    node["before"]["ppid"] == node["after"]["ppid"]
                        && node["before"]["ppid"] == pids[index + 1],
                    "ancestry",
                )?;
            }
        }
        req(
            path.iter()
                .all(|a| path.iter().all(|b| order(&a["before"], &b["after"]))),
            "ancestry",
        )?;
        alive |= check_refresh(report, item, &path)?;
    }
    Ok(alive)
}

fn check_refresh(report: &Value, item: &Value, path: &[&Value]) -> Result<bool, &'static str> {
    let refresh = &item["refresh"];
    req(
        stamp(refresh)
            && order(refresh, report)
            && matches!(
                refresh["freshness"].as_str(),
                Some("current" | "historical")
            )
            && matches!(
                refresh["result"].as_str(),
                Some("observed" | "missing" | "inaccessible")
            ),
        "fields",
    )?;
    req(
        path.iter().all(|node| order(&node["after"], refresh)),
        "freshness",
    )?;
    let current = refresh["sequence"] == report["sequence"];
    req((refresh["freshness"] == "current") == current, "freshness")?;
    let observed = &refresh["observation"];
    req(refresh.get("observation").is_some(), "fields")?;
    let mut state = "unknown";
    if refresh["result"] == "observed" {
        req(
            observation(observed)
                && observed["at"] == refresh["at"]
                && observed["sequence"] == refresh["sequence"],
            "fields",
        )?;
        if same(&item["identity"], &observed["identity"]) {
            state = if observed["zombie"] == true {
                "dead"
            } else {
                "alive"
            };
        }
    } else {
        req(observed.is_null(), "fields")?;
    }
    if !current {
        state = "unknown";
    }
    req(item["state"] == state, "item_state")?;
    Ok(state == "alive")
}

fn reasons_of(report: &Value) -> Result<Vec<&str>, &'static str> {
    let list: Option<Vec<&str>> = report["coverage_reasons"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect());
    let list =
        list.filter(|l| l.len() == report["coverage_reasons"].as_array().map_or(0, Vec::len));
    let list = list.ok_or("reasons")?;
    let sorted: BTreeSet<_> = list.iter().copied().collect();
    req(
        list.iter().all(|r| REASONS.contains(r)) && list == sorted.into_iter().collect::<Vec<_>>(),
        "reasons",
    )?;
    Ok(list)
}

fn check_unbound(report: &Value) -> Result<(), &'static str> {
    let reasons = reasons_of(report)?;
    req(
        report.get("final_scan").is_some()
            && report.get("generation").is_some()
            && report.get("root").is_some(),
        "fields",
    )?;
    req(reasons.contains(&"binding_unavailable"), "reasons")?;
    req(report["generation"].is_null(), "fields")?;
    req(reasons == ["binding_unavailable"], "reasons")?;
    req(
        report["method"] == "sampled_ancestry"
            && report["atomic"] == false
            && report["inventory"] == "unknown"
            && report["state"] == "unknown"
            && report["truncated"] == false
            && report["nodes"] == serde_json::json!([])
            && report["items"] == serde_json::json!([])
            && report["final_scan"].is_null(),
        "coverage",
    )
}

fn check_new(report: &Value, status: &Value) -> Result<(), &'static str> {
    let reasons = reasons_of(report)?;
    for key in ["final_scan", "items", "nodes", "state", "truncated"] {
        req(report.get(key).is_some(), "fields")?;
    }
    req(!reasons.contains(&"binding_unavailable"), "reasons")?;
    let zero = reasons.contains(&"evidence_unavailable");
    if zero {
        req(
            report["items"] == serde_json::json!([])
                && report["nodes"] == serde_json::json!([])
                && report["state"] == "unknown"
                && report["inventory"] == "unknown"
                && report["truncated"] == false
                && report["final_scan"].is_null(),
            "reasons",
        )?;
    } else {
        req(reasons.contains(&"sampling_interval"), "reasons")?;
    }
    req(
        report["truncated"] == reasons.contains(&"collection_truncated"),
        "reasons",
    )?;
    req(
        report["state"] != "unknown" || !reasons.is_empty(),
        "reasons",
    )?;
    for item in report["items"].as_array().into_iter().flatten() {
        req(item["basis"] == "sampled_ancestry", "basis")?;
    }
    let final_scan = &report["final_scan"];
    let exited = reasons.contains(&"root_exited_unattributable");
    let unrecorded = reasons.contains(&"final_scan_not_recorded");
    if !final_scan.is_null() {
        req(
            final_scan.as_object().is_some_and(|o| o.len() == 2)
                && int(&final_scan["at"], 1, u64::MAX)
                && int(&final_scan["sequence"], 1, u64::MAX),
            "final_scan",
        )?;
        req(exited && !unrecorded, "final_scan")?;
        req(order(final_scan, report), "final_scan")?;
        let stamps = report["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|n| [&n["before"], &n["after"]]);
        req(
            stamps.into_iter().all(|o| {
                final_scan["sequence"].as_u64() > o["sequence"].as_u64()
                    && final_scan["at"].as_u64() >= o["at"].as_u64()
            }),
            "final_scan",
        )?;
    }
    let Some(status) = status.as_str().filter(|s| !s.is_empty()) else {
        return req(status.is_null(), "fields");
    };
    if TERMINAL.contains(&status) {
        req(exited, "final_scan")?;
        req(!final_scan.is_null() || zero || unrecorded, "final_scan")
    } else {
        req(!unrecorded, "final_scan")
    }
}
