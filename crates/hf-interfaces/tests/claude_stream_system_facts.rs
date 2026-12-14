#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `system` line facts: init, observed version and background task lifecycle.
mod claude_stream_support;
use claude_stream_support::*;
use hf_domain::stream_observation::{JsonText, StreamRecord};
use serde_json::{Value, json};

fn sys(extra: Value) -> Value {
    let mut v = json!({"type": "system", "session_id": "s1"});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}
fn text(v: &str) -> JsonText {
    JsonText(v.to_owned())
}

#[test]
fn init_fact_fields() {
    let line = sys(json!({
        "subtype": "init",
        "mcp_servers": [{"name": "b", "status": "connected"}, {"name": "a"}],
        "tools": ["Bash", "Read", "Edit"],
        "model": "claude-x",
    }));
    let init = facts(&line).into_iter().nth(1).unwrap();
    assert_eq!(
        init,
        StreamRecord::Init {
            mcp_servers: Some(text(r#"[{"name":"b","status":"connected"},{"name":"a"}]"#)),
            tool_count: Some(3),
            model: Some("claude-x".into()),
        }
    );
}
#[test]
fn init_fact_rejects_wrong_shapes() {
    let line = sys(json!({
        "subtype": "init", "mcp_servers": {"a": 1}, "tools": "Bash", "model": "",
    }));
    let init = facts(&line).into_iter().nth(1).unwrap();
    assert_eq!(
        init,
        StreamRecord::Init {
            mcp_servers: None,
            tool_count: None,
            model: None
        }
    );
    let line = sys(json!({"subtype": "init", "mcp_servers": [], "tools": [], "model": 5}));
    let init = facts(&line).into_iter().nth(1).unwrap();
    assert_eq!(
        init,
        StreamRecord::Init {
            mcp_servers: Some(text("[]")),
            tool_count: Some(0),
            model: None
        }
    );
}
#[test]
fn init_model_is_capped_at_256_characters() {
    let line = sys(json!({"subtype": "init", "model": "m".repeat(300)}));
    match facts(&line).into_iter().nth(1).unwrap() {
        StreamRecord::Init { model, .. } => assert_eq!(model.unwrap().chars().count(), 256),
        other => panic!("{other:?}"),
    }
}
#[test]
fn claude_code_version_is_tracked_across_inits() {
    let mut d = decoder();
    assert_eq!(d.claude_code_version(), None);
    commit(&mut d, &init("2.1.310"));
    assert_eq!(d.claude_code_version(), Some("2.1.310"));
    commit(&mut d, &init("2.1.310"));
    assert_eq!(d.claude_code_version(), Some("2.1.310"));
    commit(&mut d, &init("2.1.312"));
    assert_eq!(d.claude_code_version(), Some("mixed"));
    // Once mixed, a later agreeing-with-nobody version stays mixed.
    commit(&mut d, &init("2.1.310"));
    assert_eq!(d.claude_code_version(), Some("mixed"));
}
#[test]
fn claude_code_version_ignores_unusable_values_and_other_subtypes() {
    let mut d = decoder();
    for value in [json!(""), json!(5), json!(null), json!(["2.1.310"])] {
        let mut line = init("x");
        line["claude_code_version"] = value;
        commit(&mut d, &line);
        assert_eq!(d.claude_code_version(), None);
    }
    let mut other = init("2.1.310");
    other["subtype"] = json!("status");
    commit(&mut d, &other);
    assert_eq!(d.claude_code_version(), None);
}
#[test]
fn claude_code_version_is_capped_at_64_characters() {
    let mut d = decoder();
    commit(&mut d, &init(&"v".repeat(80)));
    assert_eq!(d.claude_code_version(), Some("v".repeat(64).as_str()));
    // The same long version again agrees after truncation.
    commit(&mut d, &init(&"v".repeat(70)));
    assert_eq!(d.claude_code_version(), Some("v".repeat(64).as_str()));
}
#[test]
fn version_is_staged_until_commit_and_dropped_by_rollback() {
    use hf_application::backend_stream::StreamDecoder;
    let mut d = decoder();
    commit(&mut d, &init("2.1.310"));
    decode(&mut d, &init("2.1.312")).unwrap();
    assert_eq!(d.claude_code_version(), Some("mixed"));
    d.rollback();
    assert_eq!(d.claude_code_version(), Some("2.1.310"));
    decode(&mut d, &init("2.1.312")).unwrap();
    d.commit();
    assert_eq!(d.claude_code_version(), Some("mixed"));
}
fn opened(id: &str, description: &str) -> StreamRecord {
    StreamRecord::BackgroundOpened {
        id: id.into(),
        description: description.into(),
    }
}
fn closed(id: &str) -> StreamRecord {
    StreamRecord::BackgroundClosed(id.into())
}
/// The facts after the leading session fact of a system line.
fn tail(line: &Value) -> Vec<StreamRecord> {
    facts(line).into_iter().skip(1).collect()
}
fn started(extra: Value) -> Value {
    let mut line = sys(json!({"subtype": "task_started"}));
    for (k, v) in extra.as_object().unwrap() {
        line[k] = v.clone();
    }
    line
}
#[test]
fn task_started_opens_only_backgrounded_tasks_with_an_id() {
    let rows = [
        (
            json!({"task_id": "t1", "is_backgrounded": true, "description": "build"}),
            vec![opened("t1", "build")],
        ),
        (json!({"task_id": "t1", "is_backgrounded": false}), vec![]),
        (json!({"task_id": "t1"}), vec![]),
        (json!({"task_id": "t1", "is_backgrounded": 1}), vec![]),
        (json!({"is_backgrounded": true}), vec![]),
        (json!({"task_id": "", "is_backgrounded": true}), vec![]),
        (json!({"task_id": 5, "is_backgrounded": true}), vec![]),
    ];
    for (extra, expected) in rows {
        assert_eq!(tail(&started(extra.clone())), expected, "{extra}");
    }
}
#[test]
fn task_started_description_renders_like_python_str() {
    let rows = [
        (json!({}), ""),
        (json!({"description": 42}), "42"),
        (json!({"description": null}), "None"),
        (json!({"description": true}), "True"),
        (json!({"description": "x"}), "x"),
    ];
    for (extra, rendered) in rows {
        let mut line = started(json!({"task_id": "t2", "is_backgrounded": true}));
        for (k, v) in extra.as_object().unwrap() {
            line[k] = v.clone();
        }
        assert_eq!(tail(&line), vec![opened("t2", rendered)], "{extra}");
    }
}
#[test]
fn task_updated_opens_and_closes_from_the_patch() {
    let updated = |patch: Value, extra: Value| {
        let mut line = sys(json!({"subtype": "task_updated", "task_id": "t3", "patch": patch}));
        for (k, v) in extra.as_object().unwrap() {
            line[k] = v.clone();
        }
        line
    };
    let none = json!({});
    assert_eq!(
        tail(&updated(json!({"is_backgrounded": true}), none.clone())),
        vec![opened("t3", "")]
    );
    let both = updated(
        json!({"is_backgrounded": true, "status": "killed"}),
        json!({"description": "d"}),
    );
    assert_eq!(tail(&both), vec![opened("t3", "d"), closed("t3")]);
    for patch in [
        json!({"status": "running"}),
        json!("oops"),
        json!(null),
        json!({}),
    ] {
        assert_eq!(
            tail(&updated(patch.clone(), none.clone())),
            vec![],
            "{patch}"
        );
    }
    let no_id = sys(json!({"subtype": "task_updated", "patch": {"status": "completed"}}));
    assert_eq!(tail(&no_id), vec![]);
}
#[test]
fn task_notification_closes_on_terminal_statuses_only() {
    let notified = |extra: Value| {
        let mut line = sys(json!({"subtype": "task_notification"}));
        for (k, v) in extra.as_object().unwrap() {
            line[k] = v.clone();
        }
        line
    };
    assert_eq!(
        tail(&notified(json!({"task_id": "t4", "status": "running"}))),
        vec![]
    );
    assert_eq!(tail(&notified(json!({"status": "completed"}))), vec![]);
    assert_eq!(
        tail(&notified(json!({"task_id": "t4", "status": 5}))),
        vec![]
    );
    for status in [
        "completed",
        "failed",
        "killed",
        "stopped",
        "cancelled",
        "error",
    ] {
        let closes = vec![closed("t")];
        assert_eq!(
            tail(&notified(json!({"task_id": "t", "status": status}))),
            closes
        );
        let updated =
            sys(json!({"subtype": "task_updated", "task_id": "t", "patch": {"status": status}}));
        assert_eq!(tail(&updated), closes, "{status}");
    }
    for status in ["Completed", "done", "finished", ""] {
        assert_eq!(
            tail(&notified(json!({"task_id": "t", "status": status}))),
            vec![],
            "{status}"
        );
    }
}
#[test]
fn background_description_is_capped_at_500_characters() {
    let line = sys(json!({
        "subtype": "task_started", "task_id": "t", "is_backgrounded": true,
        "description": "é".repeat(600),
    }));
    match facts(&line).into_iter().nth(1).unwrap() {
        StreamRecord::BackgroundOpened { description, .. } => {
            assert_eq!(description, "é".repeat(500));
        }
        other => panic!("{other:?}"),
    }
}
