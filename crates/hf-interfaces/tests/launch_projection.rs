#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The task projection per launch: legacy documents unchanged, input channels per shape, the
//! network notice, and terminal validation against the stored launch metadata.
#[path = "launch_support/mod.rs"]
mod support;

use hf_application::task_runtime::{
    InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator,
};
use hf_domain::{
    launch_options::{Freedom, StdinShape},
    task_lifecycle::CancelIntent,
};
use hf_interfaces::task_runtime::{
    CanonicalTerminalProjection, LaunchMetadata, UNCONTROLLED_NETWORK_NOTICE, encode_metadata,
    enforcement_projection, spawn_projection, spawn_projection_for, task_finished,
    task_finished_observed, terminal_projection, terminal_projection_with_intent,
};
use serde_json::{Value, json};
use support::*;

const BASE_SPAWN: &str = "8616d41c0b9393af34656092f7aa0580f5e16dbf19853a183b290e521a9be519";
const BASE_TERMINAL_COMPLETED: &str =
    "e7b2623577b7cf3b31cb32790fa299f9d6cc377c0f3f75a5d788495ad8893afc";
const BASE_TERMINAL_FAILED: &str =
    "928624de61486f369e4e61554d17d6e4069a4f775ee3c3eef45f83704f19e3b6";
const BASE_FINISHED_COMPLETED: &str =
    "68191adb91df2c64c3ca4a9423a60874ac83ed6f9cf3cd6e31c9ad3f7a43bbe5";
const BASE_FINISHED_FAILED: &str =
    "4374bd9e7e01cf0bb6dea56777ef6a892239bea1c82e7039a6d25994415242bb";
const FINISHED: &str = "2026-01-10T10:05:00+00:00";

fn terminal<'a>(
    task: &'a hf_domain::task_read::TaskId,
    status: &'a str,
    stored: Option<&'a [u8]>,
) -> TerminalProjectionFacts<'a> {
    TerminalProjectionFacts {
        initial: facts(task, status),
        exit_code: 0,
        finished_at: FINISHED,
        output_drained: true,
        launch_metadata: stored,
    }
}
fn doc(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn legacy_projections_and_finished_events_are_unchanged_from_the_base_commit() {
    let task = task_id();
    let running = spawn_projection(&facts(&task, "running")).unwrap();
    assert_eq!(sha256_hex(&running.0), BASE_SPAWN);
    assert_eq!(running.0, running.1);
    assert_eq!(
        spawn_projection_for(&facts(&task, "running"), None).unwrap(),
        running
    );
    for (status, projection, finished) in [
        (
            "completed",
            BASE_TERMINAL_COMPLETED,
            BASE_FINISHED_COMPLETED,
        ),
        ("failed", BASE_TERMINAL_FAILED, BASE_FINISHED_FAILED),
    ] {
        let f = terminal(&task, status, None);
        assert_eq!(
            sha256_hex(&terminal_projection(&f).unwrap().0),
            projection,
            "{status}"
        );
        assert_eq!(
            sha256_hex(&task_finished(&f, 1).unwrap()),
            finished,
            "{status}"
        );
    }
    let document = doc(&running.0);
    assert_eq!(document["input_channel"], "unknown");
    assert_eq!(document["supervision"]["live_input_state"], "unknown");
    assert_eq!(
        (
            document["freedom"].as_str(),
            document["live_input"].as_bool()
        ),
        (Some("unrestricted"), Some(true))
    );
}

fn every_shape() -> Vec<Shape> {
    let mut all = Vec::new();
    for freedom in Freedom::ALL {
        // Unrestricted and live is the legacy launch, which has no v2 metadata.
        if freedom != Freedom::Unrestricted {
            all.push(Shape::live(freedom));
        }
        all.push(Shape::capped(freedom, StdinShape::Positional));
        all.push(Shape::capped(freedom, StdinShape::PipeOnce));
    }
    all
}

#[test]
fn input_channel_and_live_input_state_follow_the_shape_while_running_and_terminal() {
    let task = task_id();
    for shape in every_shape() {
        let launch = shape.launch();
        let running = doc(
            &spawn_projection_for(&facts(&task, "running"), Some(&launch))
                .unwrap()
                .0,
        );
        let stored = encode_metadata(&metadata(Some(launch.clone()))).unwrap();
        let done = doc(
            &terminal_projection(&terminal(&task, "completed", Some(&stored)))
                .unwrap()
                .0,
        );
        let live = shape.shape.is_live();
        let (running_state, terminal_state) = if live {
            ("unknown", "closed")
        } else {
            ("not_applicable", "not_applicable")
        };
        assert_eq!(running["input_channel"], running_state, "{:?}", shape.shape);
        assert_eq!(running["supervision"]["live_input_state"], running_state);
        assert_eq!(done["input_channel"], terminal_state);
        assert_eq!(done["supervision"]["live_input_state"], terminal_state);
        for d in [&running, &done] {
            assert_eq!(d["live_input"], live);
            assert_eq!(d["freedom"], shape.freedom.as_str());
            assert_eq!(d["max_turns"], json!(shape.cap));
            assert_eq!(d["reasoning_effort"], Value::Null);
        }
        assert_eq!(running["supervision"]["capture_state"], "unknown");
        assert_eq!(done["supervision"]["capture_state"], "observed_terminal");
    }
}

#[test]
fn the_enforcement_member_equals_the_python_reference_document() {
    let task = task_id();
    for freedom in Freedom::ALL {
        let launch = Shape::live(freedom).launch();
        let projected = doc(
            &spawn_projection_for(&facts(&task, "running"), Some(&launch))
                .unwrap()
                .0,
        );
        let reference = reference_enforcement(freedom);
        assert_eq!(projected["enforcement"], reference, "{freedom:?}");
        assert_eq!(enforcement_projection(&launch.enforcement), reference);
        let notes = projected["enforcement"]["caveats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| *c == READ_ONLY_NOTE)
            .count();
        assert_eq!(notes, usize::from(freedom == Freedom::ReadOnly));
        assert_eq!(
            projected["enforcement"]["publish_attempts_allowed_by_polybridge"],
            projected["enforcement"]["publish_attempts_allowed"]
        );
    }
}

fn notices(network: Option<bool>, access: hf_domain::backend_capabilities::NetworkAccess) -> Value {
    let task = task_id();
    let mut launch: LaunchMetadata = Shape {
        network,
        ..Shape::live(Freedom::Publish)
    }
    .launch();
    launch.enforcement.network_access = access;
    doc(
        &spawn_projection_for(&facts(&task, "running"), Some(&launch))
            .unwrap()
            .0,
    )["notices"]
        .clone()
}

#[test]
fn the_uncontrolled_network_notice_appears_only_for_network_true_without_a_barrier() {
    use hf_domain::backend_capabilities::NetworkAccess::{Blocked, Enabled, NotControlled};
    assert_eq!(UNCONTROLLED_NETWORK_NOTICE, reference_notice());
    assert_eq!(
        notices(Some(true), NotControlled),
        json!([reference_notice()])
    );
    for (network, access) in [
        (None, NotControlled),
        (Some(false), NotControlled),
        (Some(true), Enabled),
        (Some(true), Blocked),
    ] {
        assert_eq!(
            notices(network, access),
            json!([]),
            "{network:?} {access:?}"
        );
    }
}

#[test]
fn terminal_projection_notices_and_stored_metadata_agree() {
    let task = task_id();
    let launch = Shape {
        network: Some(true),
        ..Shape::capped(Freedom::Publish, StdinShape::PipeOnce)
    }
    .launch();
    let stored = encode_metadata(&metadata(Some(launch))).unwrap();
    let done = doc(
        &terminal_projection(&terminal(&task, "failed", Some(&stored)))
            .unwrap()
            .0,
    );
    assert_eq!(done["notices"], json!([reference_notice()]));
    assert_eq!(done["status"], "failed");
}

fn validate(
    stored_at_publication: Option<&[u8]>,
    stored_now: Option<&[u8]>,
    status: &str,
    cancel: Option<CancelIntent>,
) -> Result<(), InvalidIntent> {
    let task = task_id();
    let (header, status_bytes) = terminal_projection_with_intent(
        &terminal(&task, status, stored_at_publication),
        cancel.as_ref(),
        None,
    )?;
    let evidence = evidence(cancel);
    let now = terminal(&task, status, stored_now);
    let event = task_finished_observed(&now, 3, &evidence.observation)?;
    CanonicalTerminalProjection.validate(&evidence, &now, &header, &status_bytes, &event, 3)
}
fn stored(shape: Shape) -> Vec<u8> {
    encode_metadata(&metadata(Some(shape.launch()))).unwrap()
}

#[test]
fn terminal_validation_accepts_the_matching_launch_and_refuses_every_mismatch() {
    let read_only = stored(Shape::live(Freedom::ReadOnly));
    let capped = stored(Shape::capped(Freedom::ReadOnly, StdinShape::Positional));
    let publish = stored(Shape::live(Freedom::Publish));
    for status in ["completed", "failed"] {
        assert_eq!(validate(None, None, status, None), Ok(()));
        assert_eq!(
            validate(Some(&read_only), Some(&read_only), status, None),
            Ok(())
        );
        assert_eq!(validate(Some(&capped), Some(&capped), status, None), Ok(()));
        // Built for one launch, stored as another (or as legacy), and the reverse.
        assert_eq!(
            validate(Some(&read_only), None, status, None),
            Err(InvalidIntent)
        );
        assert_eq!(
            validate(None, Some(&read_only), status, None),
            Err(InvalidIntent)
        );
        assert_eq!(
            validate(Some(&read_only), Some(&publish), status, None),
            Err(InvalidIntent)
        );
        // Same freedom, different input shape: the input channel differs.
        assert_eq!(
            validate(Some(&read_only), Some(&capped), status, None),
            Err(InvalidIntent)
        );
        assert_eq!(
            validate(Some(&capped), Some(&read_only), status, None),
            Err(InvalidIntent)
        );
    }
    let cancel = CancelIntent {
        sequence: 1,
        reason: "user_requested".into(),
        accepted_at: "2026-01-10T10:01:00+00:00".into(),
    };
    assert_eq!(
        validate(
            Some(&capped),
            Some(&capped),
            "cancelled",
            Some(cancel.clone())
        ),
        Ok(())
    );
    assert_eq!(
        validate(Some(&capped), Some(&publish), "cancelled", Some(cancel)),
        Err(InvalidIntent)
    );
}

#[test]
fn undecodable_stored_metadata_is_refused_by_terminal_validation() {
    let task = task_id();
    let good = stored(Shape::live(Freedom::ReadOnly));
    let mut bad = good.clone();
    bad.push(b' ');
    for broken in [
        b"not json".as_slice(),
        b"{}".as_slice(),
        b"".as_slice(),
        bad.as_slice(),
    ] {
        assert_eq!(
            terminal_projection(&terminal(&task, "completed", Some(broken))),
            Err(InvalidIntent)
        );
        assert_eq!(
            validate(Some(&good), Some(broken), "completed", None),
            Err(InvalidIntent)
        );
    }
}

#[test]
fn neither_metadata_nor_projections_contain_the_positional_prompt() {
    let prompt = "UNIQUE-POSITIONAL-PROMPT-4d2a";
    let shape = Shape::capped(Freedom::WriteInRepo, StdinShape::Positional);
    let meta = metadata(Some(shape.launch()));
    let (_, v) = declared_request(&shape.options(), shape.shape);
    let mut intent = intent_for(&v, &meta);
    intent.prompt = prompt.into();
    let task = task_id();
    let launch = shape.launch();
    let running = spawn_projection_for(&facts(&task, "running"), Some(&launch)).unwrap();
    let done = terminal_projection(&terminal(&task, "completed", Some(&intent.metadata))).unwrap();
    for bytes in [&intent.metadata, &running.0, &running.1, &done.0, &done.1] {
        assert!(!String::from_utf8_lossy(bytes).contains(prompt));
    }
}
