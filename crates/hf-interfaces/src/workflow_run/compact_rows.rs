use super::{output::*, resources::clipped_array};

pub(super) fn messages(run: &JsonObject, result: &mut JsonObject) {
    if !run.contains_key("messages") {
        return;
    }
    let pending = |o: &JsonObject| ["queued", "delivering"].contains(&text(o, "status"));
    let (mut open, closed): (Vec<_>, Vec<_>) = nodes(run, "messages").partition(|o| pending(o));
    open.extend(&closed[closed.len().saturating_sub(8)..]);
    open.sort_by(|a, b| compare_int(a.get("seq"), b.get("seq")));
    let mut truncated = open.len() != arr(run, "messages").len();
    let rows = open
        .into_iter()
        .map(|o| {
            let mut row = select(o, |k, _| k != "text");
            if let Some(s) = o.get("text").and_then(Json::as_str) {
                let short = s.chars().count() > 200;
                row.insert("text", cut(s, 200));
                row.insert("text_truncated", Json::Bool(short));
                truncated |= short;
            }
            truncated |= has(&row, "text_truncated");
            Json::Object(row)
        })
        .collect();
    result.insert("messages", Json::Array(rows));
    result.insert("messages_truncated", Json::Bool(truncated));
}

fn compare_int(a: Option<&Json>, b: Option<&Json>) -> std::cmp::Ordering {
    a.and_then(Json::as_int).cmp(&b.and_then(Json::as_int))
}

pub(super) fn interaction(run: &JsonObject, result: &mut JsonObject) {
    if let Some(state) = run.get("interaction_state") {
        result.insert("interaction_state", state.clone());
    }
    if run.contains_key("interaction_history") {
        let history = arr(run, "interaction_history");
        let mut truncated = history.len() > 8 || has(run, "interaction_history_truncated");
        let rows = history[history.len().saturating_sub(8)..]
            .iter()
            .filter_map(Json::as_object)
            .map(|o| {
                let mut row = o.clone();
                let answer = text(o, "answer");
                let short = has(o, "answer_truncated") || answer.chars().count() > 200;
                row.insert("answer", cut(answer, 200));
                row.insert("answer_truncated", Json::Bool(short));
                truncated |= short;
                Json::Object(row)
            })
            .collect();
        result.insert("interaction_history", Json::Array(rows));
        result.insert("interaction_history_truncated", Json::Bool(truncated));
    }
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

pub(super) fn question_items(question: &str) -> Json {
    let lines = question.split([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ]);
    Json::Array(
        lines
            .filter(|line| {
                let mut chars = line.trim_start_matches(python_space).chars().peekable();
                let first = chars.next();
                let bullet = matches!(first, Some('-' | '*' | '+'));
                let numbered = first.is_some_and(decimal) && {
                    while chars.peek().copied().is_some_and(decimal) {
                        chars.next();
                    }
                    matches!(chars.next(), Some('.' | ')'))
                };
                (bullet || numbered) && chars.next().is_some_and(python_space)
            })
            .map(Json::text)
            .collect(),
    )
}

pub(super) fn decimal(c: char) -> bool {
    // Unicode decimal digits used by the Python list-item pattern.
    matches!(u32::from(c), 0x30..=0x39 | 0x660..=0x669 | 0x6f0..=0x6f9 | 0x7c0..=0x7c9 | 0x966..=0x96f | 0x9e6..=0x9ef | 0xa66..=0xa6f | 0xae6..=0xaef | 0xb66..=0xb6f | 0xbe6..=0xbef | 0xc66..=0xc6f | 0xce6..=0xcef | 0xd66..=0xd6f | 0xde6..=0xdef | 0xe50..=0xe59 | 0xed0..=0xed9 | 0xf20..=0xf29 | 0x1040..=0x1049 | 0x1090..=0x1099 | 0x17e0..=0x17e9 | 0x1810..=0x1819 | 0x1946..=0x194f | 0x19d0..=0x19d9 | 0x1a80..=0x1a89 | 0x1a90..=0x1a99 | 0x1b50..=0x1b59 | 0x1bb0..=0x1bb9 | 0x1c40..=0x1c49 | 0x1c50..=0x1c59 | 0xa620..=0xa629 | 0xa8d0..=0xa8d9 | 0xa900..=0xa909 | 0xa9d0..=0xa9d9 | 0xa9f0..=0xa9f9 | 0xaa50..=0xaa59 | 0xabf0..=0xabf9 | 0xff10..=0xff19 | 0x104a0..=0x104a9 | 0x10d30..=0x10d39 | 0x11066..=0x1106f | 0x110f0..=0x110f9 | 0x11136..=0x1113f | 0x111d0..=0x111d9 | 0x112f0..=0x112f9 | 0x11450..=0x11459 | 0x114d0..=0x114d9 | 0x11650..=0x11659 | 0x116c0..=0x116c9 | 0x11730..=0x11739 | 0x118e0..=0x118e9 | 0x11950..=0x11959 | 0x11c50..=0x11c59 | 0x11d50..=0x11d59 | 0x11da0..=0x11da9 | 0x11f50..=0x11f59 | 0x16a60..=0x16a69 | 0x16ac0..=0x16ac9 | 0x16b50..=0x16b59 | 0x1d7ce..=0x1d7ff | 0x1e140..=0x1e149 | 0x1e2f0..=0x1e2f9 | 0x1e4f0..=0x1e4f9 | 0x1e950..=0x1e959 | 0x1fbf0..=0x1fbf9)
}

pub(super) fn items(o: &JsonObject, key: &str, question: &str) -> Json {
    o.get(key)
        .filter(|v| {
            v.as_array()
                .is_some_and(|a| a.iter().all(|i| i.as_str().is_some()))
        })
        .cloned()
        .unwrap_or_else(|| question_items(question))
}

fn pending_input(row: &JsonObject) -> Json {
    let mut entry = ordered(
        row,
        &[
            "workflow_run_id",
            "workflow_name",
            "node_id",
            "node_title",
            "decision_id",
            "kind",
            "backend",
            "model",
            "resume_hint",
        ],
        200,
    );
    entry.insert("path", clipped_array(row, "path", 16));
    for key in [
        "waiting_since",
        "waiting_seconds",
        "optional_review_skip_available",
    ] {
        if let Some(v) = row.get(key).filter(|v| scalar(v)) {
            entry.insert(key, v.as_str().map_or_else(|| v.clone(), |s| cut(s, 100)));
        }
    }
    let question = row.get("question").map_or_else(String::new, string);
    let choices = items(row, "question_items", &question);
    entry.insert("question", Json::Str(question));
    entry.insert("question_items", choices);
    Json::Object(entry)
}

fn pending_attention(row: &JsonObject) -> Json {
    let mut entry = ordered(
        row,
        &[
            "workflow_run_id",
            "workflow_name",
            "node_id",
            "node_title",
            "path",
            "status",
            "reason",
            "attention_checkpoint_id",
            "parent_workflow_run_id",
            "child_workflow_run_id",
            "execution_id",
        ],
        300,
    );
    if row.get("path").and_then(Json::as_array).is_some() {
        entry.insert("path", clipped_array(row, "path", 16));
    }
    for key in ["waiting_since", "waiting_seconds"] {
        if let Some(v @ (Json::Int(_) | Json::Float(_) | Json::Bool(_))) = row.get(key) {
            entry.insert(key, v.clone());
        }
    }
    Json::Object(entry)
}

pub(super) fn waiting(run: &JsonObject, result: &mut JsonObject) {
    if run.get("pending_inputs").and_then(Json::as_array).is_some() {
        let rows: Vec<_> = nodes(run, "pending_inputs").map(pending_input).collect();
        let n = rows.len();
        result.insert("pending_inputs", Json::Array(rows));
        result.insert("pending_input_count", count(n));
    }
    if run
        .get("pending_attention")
        .and_then(Json::as_array)
        .is_some()
    {
        result.insert(
            "pending_attention",
            Json::Array(
                nodes(run, "pending_attention")
                    .map(pending_attention)
                    .collect(),
            ),
        );
        result.insert(
            "pending_attention_count",
            count(arr(run, "pending_attention").len()),
        );
    }
    if let Some(receipt) = run.get("input_delivery_receipt").and_then(Json::as_object) {
        let mut bounded = select(receipt, |k, v| {
            [
                "workflow_run_id",
                "decision_id",
                "accepted_at",
                "delivery_id",
            ]
            .contains(&k)
                && scalar(v)
        });
        for (k, v) in receipt.iter() {
            if bounded.contains_key(k)
                && let Some(s) = v.as_str()
            {
                bounded.insert(k, cut(s, 100));
            }
        }
        result.insert("input_delivery_receipt", Json::Object(bounded));
    }
    if let Some(source) = run.get("input_source").and_then(Json::as_object) {
        result.insert(
            "input_source",
            obj([
                ("workflow_run_id", clipped(source, "workflow_run_id", 100)),
                ("workflow_name", clipped(source, "workflow_name", 200)),
                ("path", clipped_array(source, "path", 16)),
            ]),
        );
    }
}
