#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Synthetic Claude task frames for the bounded background decoder.
use hf_domain::backend::BackendError;
use hf_interfaces::claude_ndjson::{
    BackgroundFrame, BackgroundKind, Decoder, Limits, Outcome, decode_background_frame,
};

const SESSION: &str = "session-1";
const TASK: &str = "task-1";

fn frame(body: &str) -> Vec<u8> {
    body.as_bytes().to_vec()
}

fn decode(body: &str) -> Result<Option<BackgroundFrame>, BackendError> {
    decode_background_frame(&frame(body), SESSION, Limits::default())
}

fn expected(kind: BackgroundKind) -> Result<Option<BackgroundFrame>, BackendError> {
    Ok(Some(BackgroundFrame {
        session_id: SESSION.to_owned(),
        task_id: TASK.to_owned(),
        run_id: None,
        tool_use_id: None,
        kind,
    }))
}

#[test]
fn synthetic_start_preserves_foreground_and_background_distinction() {
    let prefix = r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":"#;
    assert_eq!(
        decode(&format!("{prefix}true}}")),
        expected(BackgroundKind::Started { backgrounded: true })
    );
    assert_eq!(
        decode(&format!("{prefix}false}}")),
        expected(BackgroundKind::Started {
            backgrounded: false
        })
    );
}

#[test]
fn synthetic_updates_and_notifications_keep_distinct_terminal_vocabulary() {
    let update = |status: &str| {
        format!(
            r#"{{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{{"status":"{status}"}}}}"#
        )
    };
    let notification = |status: &str| {
        format!(
            r#"{{"type":"system","subtype":"task_notification","session_id":"session-1","task_id":"task-1","status":"{status}"}}"#
        )
    };

    assert_eq!(
        decode(&update("completed")),
        expected(BackgroundKind::UpdateCompleted)
    );
    assert_eq!(
        decode(&update("killed")),
        expected(BackgroundKind::UpdateKilled)
    );
    assert_eq!(
        decode(&notification("completed")),
        expected(BackgroundKind::NotificationCompleted)
    );
    assert_eq!(
        decode(&notification("stopped")),
        expected(BackgroundKind::NotificationStopped)
    );
}

#[test]
fn statusless_object_patch_is_neutral_progress_and_unrelated_frames_are_absent() {
    let progress = r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"title":"synthetic label"}}"#;
    assert_eq!(decode(progress), expected(BackgroundKind::Progress));
    assert_eq!(
        decode(r#"{"type":"assistant","session_id":"session-1","message":{"content":[]}}"#),
        Ok(None)
    );
    assert_eq!(
        decode(r#"{"type":"system","subtype":"init","session_id":"session-1"}"#),
        Ok(None)
    );
}

#[test]
fn null_parent_is_accepted_as_root_provenance() {
    let null_parent = r#"{"type":"system","subtype":"task_started","session_id":"session-1","parent_tool_use_id":null,"task_id":"task-1","is_backgrounded":true}"#;
    assert_eq!(
        decode(null_parent),
        expected(BackgroundKind::Started { backgrounded: true })
    );
}

#[test]
fn framing_accepts_one_line_with_optional_lf_or_crlf_only() {
    let body = br#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":true}"#;
    assert_eq!(
        decode_background_frame(body, SESSION, Limits::default()),
        expected(BackgroundKind::Started { backgrounded: true })
    );

    let mut lf = body.to_vec();
    lf.push(b'\n');
    assert_eq!(
        decode_background_frame(&lf, SESSION, Limits::default()),
        expected(BackgroundKind::Started { backgrounded: true })
    );

    let mut crlf = body.to_vec();
    crlf.extend_from_slice(b"\r\n");
    assert_eq!(
        decode_background_frame(&crlf, SESSION, Limits::default()),
        expected(BackgroundKind::Started { backgrounded: true })
    );

    let mut two_lines = body.to_vec();
    two_lines.extend_from_slice(b"\n{}");
    assert_eq!(
        decode_background_frame(&two_lines, SESSION, Limits::default()),
        Err(BackendError::Shape)
    );
    let mut interior_cr = body.to_vec();
    interior_cr.insert(10, b'\r');
    assert_eq!(
        decode_background_frame(&interior_cr, SESSION, Limits::default()),
        Err(BackendError::Shape)
    );
}

#[test]
fn malformed_target_shapes_and_session_binding_fail_closed() {
    for malformed in [
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1"}"#,
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":7,"is_backgrounded":true}"#,
        r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":null}"#,
        r#"{"type":"system","subtype":"task_notification","session_id":"session-1","task_id":"task-1"}"#,
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":1}"#,
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":true"#,
    ] {
        assert_eq!(decode(malformed), Err(BackendError::Shape), "{malformed}");
    }

    let targeted = r#"{"type":"system","subtype":"task_started","session_id":"other-session","task_id":"task-1","is_backgrounded":true}"#;
    assert_eq!(
        decode_background_frame(targeted.as_bytes(), SESSION, Limits::default()),
        Err(BackendError::Session)
    );

    let oversized_session = format!(
        r#"{{"type":"system","subtype":"task_started","session_id":"{}","task_id":"task-1","is_backgrounded":true}}"#,
        "s".repeat(Limits::default().max_identifier_bytes + 1)
    );
    assert_eq!(decode(&oversized_session), Err(BackendError::Budget));

    for malformed_identifier in [
        r#"{"type":"system","subtype":"task_started","session_id":"","task_id":"task-1","is_backgrounded":true}"#,
        r#"{"type":"system","subtype":"task_started","session_id":"session\u0001","task_id":"task-1","is_backgrounded":true}"#,
    ] {
        assert_eq!(decode(malformed_identifier), Err(BackendError::Shape));
    }
}

#[test]
fn subagent_provenance_unknown_states_and_crossed_vocabulary_are_refused() {
    let parent = r#"{"type":"system","subtype":"task_started","session_id":"session-1","parent_tool_use_id":"tool-1","task_id":"task-1","is_backgrounded":true}"#;
    assert_eq!(decode(parent), Err(BackendError::Unsupported));

    for malformed_parent in [
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","parent_tool_use_id":"","task_id":"task-1","is_backgrounded":true}"#,
        r#"{"type":"system","subtype":"task_started","session_id":"session-1","parent_tool_use_id":7,"task_id":"task-1","is_backgrounded":true}"#,
    ] {
        assert_eq!(decode(malformed_parent), Err(BackendError::Shape));
    }

    for unsupported in [
        r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"status":"failed"}}"#,
        r#"{"type":"system","subtype":"task_notification","session_id":"session-1","task_id":"task-1","status":"killed"}"#,
        r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"status":"stopped"}}"#,
        r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"is_backgrounded":true}}"#,
    ] {
        assert_eq!(
            decode(unsupported),
            Err(BackendError::Unsupported),
            "{unsupported}"
        );
    }

    let malformed_flag = r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"is_backgrounded":"yes"}}"#;
    assert_eq!(decode(malformed_flag), Err(BackendError::Shape));

    let nested_effect = r#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":true,"message":{"content":[{"type":"tool_use"}]}}"#;
    assert_eq!(decode(nested_effect), Err(BackendError::Unsupported));
}

#[test]
fn duplicate_keys_are_rejected_in_targeted_frames() {
    let duplicate_session = r#"{"type":"system","subtype":"task_started","session_id":"session-1","session_id":"session-1","task_id":"task-1","is_backgrounded":true}"#;
    let duplicate_patch_status = r#"{"type":"system","subtype":"task_updated","session_id":"session-1","task_id":"task-1","patch":{"status":"completed","status":"killed"}}"#;
    assert_eq!(decode(duplicate_session), Err(BackendError::Shape));
    assert_eq!(decode(duplicate_patch_status), Err(BackendError::Shape));
}

#[test]
fn identifier_line_and_dynamic_identifier_budgets_are_enforced() {
    let oversized_task = "x".repeat(Limits::default().max_identifier_bytes + 1);
    let too_long = format!(
        r#"{{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"{oversized_task}","is_backgrounded":true}}"#
    );
    assert_eq!(decode(&too_long), Err(BackendError::Budget));

    let valid = br#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":true}"#;
    let line_limited = Limits {
        max_line_bytes: valid.len() - 1,
        ..Limits::default()
    };
    assert_eq!(
        decode_background_frame(valid, SESSION, line_limited),
        Err(BackendError::Budget)
    );

    let dynamic_limited = Limits {
        max_event_bytes: SESSION.len() + TASK.len() - 1,
        ..Limits::default()
    };
    assert_eq!(
        decode_background_frame(valid, SESSION, dynamic_limited),
        Err(BackendError::Budget)
    );

    let exact_line = Limits {
        max_line_bytes: valid.len(),
        ..Limits::default()
    };
    assert_eq!(
        decode_background_frame(valid, SESSION, exact_line),
        expected(BackgroundKind::Started { backgrounded: true })
    );
    let exact_dynamic = Limits {
        max_event_bytes: SESSION.len() + TASK.len(),
        ..Limits::default()
    };
    assert_eq!(
        decode_background_frame(valid, SESSION, exact_dynamic),
        expected(BackgroundKind::Started { backgrounded: true })
    );

    let invalid_limits = Limits {
        max_line_bytes: 0,
        ..Limits::default()
    };
    assert_eq!(
        decode_background_frame(valid, SESSION, invalid_limits),
        Err(BackendError::Budget)
    );
}

#[test]
fn existing_decoder_path_remains_sticky_for_a_targeted_background_frame() {
    let attempt = hf_domain::ownership::Id::new("a1b2c3d4e5f60718a1b2c3d4e5f60718".into()).unwrap();
    let mut input = br#"{"type":"system","subtype":"task_started","session_id":"session-1","task_id":"task-1","is_backgrounded":true}"#.to_vec();
    input.push(b'\n');
    let mut fixture = Decoder::new(attempt.clone(), Limits::default()).unwrap();
    assert!(matches!(fixture.feed(&input).outcome, Outcome::Fault(_)));
    assert_eq!(fixture.feed(&input).consumed, 0);

    let mut production = Decoder::new_production(attempt, Limits::default()).unwrap();
    assert!(matches!(production.feed(&input).outcome, Outcome::Fault(_)));
    assert_eq!(production.feed(&input).consumed, 0);
}
