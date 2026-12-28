pub(super) use hf_domain::workflow::{
    json::{Json, JsonObject},
    tree::{nodes, text},
};
use hf_domain::workflow_run::status::RunStatus;
use std::collections::BTreeSet;

pub(super) fn object<const N: usize>(fields: [(&str, Json); N]) -> JsonObject {
    JsonObject::from_entries(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}
pub(super) fn obj<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Object(object(fields))
}
pub(super) fn map<'a>(source: &'a JsonObject, key: &str) -> &'a JsonObject {
    static EMPTY: std::sync::LazyLock<JsonObject> = std::sync::LazyLock::new(JsonObject::new);
    source.get(key).and_then(Json::as_object).unwrap_or(&EMPTY)
}
pub(super) fn arr<'a>(source: &'a JsonObject, key: &str) -> &'a [Json] {
    source
        .get(key)
        .and_then(Json::as_array)
        .map_or(&[], Vec::as_slice)
}
pub(super) fn val(source: &JsonObject, key: &str) -> Json {
    source.get(key).cloned().unwrap_or(Json::Null)
}
pub(super) fn count(n: usize) -> Json {
    Json::int(n as i64)
}
pub(super) fn cut(text: &str, n: usize) -> Json {
    Json::Str(text.chars().take(n).collect())
}
pub(super) fn string(v: &Json) -> String {
    v.as_str()
        .map_or_else(|| crate::workflow::repr::repr_of(v), str::to_string)
}
pub(super) fn clipped(o: &JsonObject, key: &str, n: usize) -> Json {
    o.get(key)
        .map_or_else(|| Json::text(""), |v| cut(&string(v), n))
}
pub(super) fn scalar(v: &Json) -> bool {
    !matches!(v, Json::Array(_) | Json::Object(_))
}
pub(super) fn truth(v: &Json) -> bool {
    match v {
        Json::Null => false,
        Json::Bool(b) => *b,
        Json::Int(n) => !n.is_zero(),
        Json::Float(n) => *n != 0.0,
        Json::Str(s) => !s.is_empty(),
        Json::Array(a) => !a.is_empty(),
        Json::Object(o) => !o.is_empty(),
    }
}
pub(super) fn has(o: &JsonObject, key: &str) -> bool {
    o.get(key).is_some_and(truth)
}
pub(super) fn select(o: &JsonObject, keep: impl Fn(&str, &Json) -> bool) -> JsonObject {
    JsonObject::from_entries(
        o.iter()
            .filter(|(k, v)| keep(k, v))
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
pub(super) fn merge(o: &mut JsonObject, from: &JsonObject) {
    for (k, v) in from.iter() {
        o.insert(k, v.clone());
    }
}
pub(super) fn ordered(o: &JsonObject, keys: &[&str], n: usize) -> JsonObject {
    JsonObject::from_entries(
        keys.iter()
            .filter(|k| o.contains_key(k))
            .map(|k| (k.to_string(), clipped(o, k, n)))
            .collect(),
    )
}
pub(super) fn terminal(o: &JsonObject) -> bool {
    RunStatus::parse(text(o, "status")).is_some_and(RunStatus::is_terminal)
}
pub(super) fn backends(run: &JsonObject) -> Json {
    let def = map(run, "definition");
    let items: BTreeSet<_> = std::iter::once(map(def, "orchestrator"))
        .chain(nodes(def, "nodes").map(|n| map(n, "agent")))
        .filter(|c| has(c, "backend"))
        .map(|c| {
            string(&val(c, "backend"))
                .chars()
                .take(100)
                .collect::<String>()
        })
        .collect();
    Json::Array(items.into_iter().take(20).map(Json::Str).collect())
}
pub(super) fn last_decision(run: &JsonObject, n: usize) -> Json {
    Json::Array(
        nodes(run, "decisions")
            .last()
            .map(|d| obj([("reason", clipped(d, "reason", n))]))
            .into_iter()
            .collect(),
    )
}
pub(super) fn steering(run: &JsonObject) -> JsonObject {
    let ledger = map(run, "steering");
    if ledger.is_empty() {
        return JsonObject::new();
    }
    object([
        (
            "steering_summary",
            obj([
                ("steering_version", Json::int(1)),
                ("owner", val(ledger, "owner")),
                ("interaction_epoch", val(run, "interaction_epoch")),
                ("control_revision", val(ledger, "control_revision")),
                ("sequence", val(ledger, "sequence")),
                ("episode_id", Json::Null),
                ("state", Json::text("idle")),
                ("steering_revision", Json::Null),
                ("hold", Json::Bool(false)),
                ("latest_reply_ref", Json::Null),
                ("replan_history_incomplete", Json::Bool(false)),
                ("normal_execution_history_incomplete", Json::Bool(false)),
            ]),
        ),
        ("pending_steering_count", Json::int(0)),
    ])
}
