use super::{Json, field, parse, string};

#[derive(Default)]
pub(super) struct RuleChanges {
    pub(super) provisional: usize,
    pub(super) completion_required: usize,
}

pub(super) fn apply_completion_rule(
    case: &Json,
    expected: &mut Json,
    statuses: &mut [Json],
    changes: &mut RuleChanges,
) -> bool {
    let mut last_terminal = None;
    let mut saw_error = false;
    let mut saw_failure = false;
    for spec in field(case, "lines").as_array().unwrap() {
        // Terminal events in this corpus are plain strings; generated specs hold bounds, notices and noise.
        let Some(event) = spec.as_str().and_then(|line| parse(line).ok()) else {
            continue;
        };
        match event
            .as_object()
            .and_then(|obj| obj.get("type"))
            .and_then(Json::as_str)
        {
            Some("error") => {
                saw_error = true;
                last_terminal = Some("error");
            }
            Some("turn.completed") => last_terminal = Some("turn.completed"),
            Some(kind) if kind.ends_with(".failed") => saw_failure = true,
            _ => {}
        }
    }
    if field(expected, "is_error") == &Json::Bool(true) && saw_error && !saw_failure {
        expected
            .as_object_mut()
            .unwrap()
            .insert("is_error", Json::Null);
        changes.provisional += 1;
    }
    if string(&statuses[0]) == "completed" && last_terminal != Some("turn.completed") {
        statuses[0] = Json::text("failed");
        changes.completion_required += 1;
        return true;
    }
    false
}
