use super::output::*;

pub(super) fn usage_recovery(recovery: &JsonObject) -> Json {
    let choices = nodes(recovery, "choices")
        .take(20)
        .map(|row| {
            let candidate = map(row, "candidate");
            let bounded = JsonObject::from_entries(
                candidate
                    .iter()
                    .filter(|(k, _)| {
                        ["backend", "model", "reasoning_effort", "max_turns"].contains(k)
                    })
                    .map(|(k, v)| {
                        (
                            k.to_string(),
                            if v.is_null() {
                                Json::Null
                            } else {
                                cut(&string(v), 100)
                            },
                        )
                    })
                    .collect(),
            );
            obj([
                ("answer", clipped(row, "answer", 100)),
                ("candidate", Json::Object(bounded)),
            ])
        })
        .collect();
    let diagnostic = map(recovery, "failure_diagnostic");
    let diagnostic = JsonObject::from_entries(
        diagnostic
            .iter()
            .filter_map(|(k, v)| {
                let value = match k {
                    "http_status" | "reset_at" => v.clone(),
                    "category" | "reason" | "source" | "provider_code" => cut(&string(v), 500),
                    _ => return None,
                };
                Some((k.to_string(), value))
            })
            .collect(),
    );
    obj([
        ("decision_id", clipped(recovery, "decision_id", 100)),
        ("choices", Json::Array(choices)),
        ("failure_diagnostic", Json::Object(diagnostic)),
    ])
}
