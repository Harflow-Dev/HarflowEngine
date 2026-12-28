#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Launch metadata: legacy bytes unchanged, the v2 round trip, tampering, and agreement with the
//! declaration the owner will see.
#[path = "launch_support/mod.rs"]
mod support;

use hf_application::task_runtime::{InitialIntentValidator, InvalidIntent};
use hf_domain::{
    launch_options::{ClaudePromptPolicy, Freedom, ReasoningEffort, StdinShape},
    ownership::PreparedRequest,
    task_runtime::{BackgroundRequirement::Required, LaunchIntentCreate},
};
use hf_interfaces::task_runtime::{
    CanonicalLaunchValidator, InitialLaunchMetadata, LaunchValidator, decode_metadata,
    encode_metadata,
};
use serde_json::{Value, json};
use support::*;

/// SHA-256 of the metadata bytes the base commit (2857e97) wrote for `legacy_metadata`.
const BASE_METADATA: &str = "70f84107e9ed0837281d989b580a65efd7e42b01aa1a49dc301474951d2d0b34";

fn legacy_metadata() -> InitialLaunchMetadata {
    metadata_for(&legacy_invitation(), None)
}
fn json_of(m: &InitialLaunchMetadata) -> Value {
    serde_json::from_slice(&encode_metadata(m).unwrap()).unwrap()
}
fn reencode(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn legacy_metadata_bytes_are_unchanged_from_the_base_commit() {
    let bytes = encode_metadata(&legacy_metadata()).unwrap();
    assert_eq!(sha256_hex(&bytes), BASE_METADATA);
    let document: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(document["permission"], "unrestricted");
    assert_eq!(document["policy"], "first-public-task-v1");
    assert!(document.get("launch").is_none() && document.get("enforcement").is_none());
    assert_eq!(decode_metadata(&bytes).unwrap(), legacy_metadata());
}

fn every_shape() -> Vec<Shape> {
    let mut all = Vec::new();
    for freedom in Freedom::ALL {
        all.push(Shape::live(freedom));
        all.push(Shape::capped(freedom, StdinShape::Positional));
        all.push(Shape::capped(freedom, StdinShape::PipeOnce));
    }
    all
}

#[test]
fn every_v2_launch_round_trips_with_its_freedom_and_policy() {
    for shape in every_shape() {
        if shape.options().is_legacy() && shape.shape.is_live() {
            continue;
        }
        let metadata = metadata(Some(shape.launch()));
        let bytes = encode_metadata(&metadata).unwrap();
        assert_eq!(decode_metadata(&bytes).unwrap(), metadata);
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["permission"], shape.freedom.as_str());
        assert_eq!(document["policy"], "public-task-v2");
        assert_eq!(document["enforcement"]["freedom"], shape.freedom.as_str());
        assert_eq!(document["launch"]["stdin"], shape.shape.token());
        assert_eq!(document["launch"]["max_turns"], json!(shape.cap));
        assert!(document["launch"].get("prompt_policy").is_none());
    }
}

#[test]
fn the_launch_members_carry_cap_effort_network_and_model() {
    let full = Shape {
        cap: Some(i128::from(i64::MAX)),
        model: Some("claude-\u{e9}"),
        effort: Some(ReasoningEffort::Xhigh),
        network: Some(true),
        ..Shape::capped(Freedom::Publish, StdinShape::PipeOnce)
    };
    let metadata = metadata(Some(full.launch()));
    let document = json_of(&metadata);
    assert_eq!(
        document["launch"],
        json!({"max_turns": i64::MAX, "reasoning_effort": "xhigh", "network": true, "stdin": "pipe_once"})
    );
    assert_eq!(document["model"], "claude-\u{e9}");
    assert_eq!(decode_metadata(&reencode(&document)).unwrap(), metadata);
}

#[test]
fn linux_policy_is_serialized_inside_launch_and_positional_metadata_is_rejected() {
    let mut launch = Shape::capped(Freedom::WriteInRepo, StdinShape::PipeOnce).launch();
    launch.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    let linux_metadata = metadata(Some(launch));
    let document = json_of(&linux_metadata);
    assert_eq!(
        document["launch"]["prompt_policy"],
        "claude-prompt-linux-stdin-v1"
    );
    assert_eq!(
        decode_metadata(&reencode(&document)).unwrap(),
        linux_metadata
    );

    let mut positional = Shape::capped(Freedom::WriteInRepo, StdinShape::Positional).launch();
    positional.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    assert_eq!(
        encode_metadata(&metadata(Some(positional))),
        Err(InvalidIntent)
    );
    let mut tampered = document;
    tampered["launch"]["prompt_policy"] = "unknown-v1".into();
    assert_eq!(decode_metadata(&reencode(&tampered)), Err(InvalidIntent));
}

#[test]
fn an_unrestricted_launch_with_options_or_a_capped_shape_is_v2_not_legacy() {
    for shape in [
        Shape {
            model: Some("m"),
            ..Shape::live(Freedom::Unrestricted)
        },
        Shape::capped(Freedom::Unrestricted, StdinShape::Positional),
        Shape {
            network: Some(true),
            ..Shape::live(Freedom::Unrestricted)
        },
    ] {
        let document = json_of(&metadata(Some(shape.launch())));
        assert_eq!(document["policy"], "public-task-v2");
    }
}

#[test]
fn an_encode_that_contradicts_itself_is_refused() {
    let live = Shape::live(Freedom::Publish);
    let mut capped_live = live.launch();
    capped_live.options.max_turns = hf_domain::launch_options::TurnCap::new(2);
    let mut uncapped = Shape::capped(Freedom::Publish, StdinShape::Positional).launch();
    uncapped.options.max_turns = None;
    let mut freedom = live.launch();
    freedom.enforcement.freedom = Freedom::ReadOnly;
    // A v2 envelope around the legacy launch is never written.
    let legacy = Shape::live(Freedom::Unrestricted).launch();
    for launch in [capped_live, uncapped, freedom, legacy] {
        assert_eq!(encode_metadata(&metadata(Some(launch))), Err(InvalidIntent));
    }
    let mut model_mismatch = metadata(Some(
        Shape {
            model: Some("m"),
            ..live
        }
        .launch(),
    ));
    model_mismatch.model = Some("other".into());
    assert_eq!(encode_metadata(&model_mismatch), Err(InvalidIntent));
    model_mismatch.model = None;
    assert_eq!(encode_metadata(&model_mismatch), Err(InvalidIntent));
}

fn publish_document() -> Value {
    json_of(&metadata(Some(
        Shape::capped(Freedom::Publish, StdinShape::Positional).launch(),
    )))
}
fn refused_after(edit: impl FnOnce(&mut Value)) {
    let mut document = publish_document();
    edit(&mut document);
    assert_eq!(
        decode_metadata(&reencode(&document)),
        Err(InvalidIntent),
        "{document}"
    );
}

#[test]
fn tampered_enforcement_is_refused() {
    assert!(decode_metadata(&reencode(&publish_document())).is_ok());
    refused_after(|d| d["enforcement"]["freedom"] = "read_only".into());
    refused_after(|d| d["enforcement"]["local_commit"] = "maybe".into());
    refused_after(|d| d["enforcement"]["network_access"] = "blocked-ish".into());
    refused_after(|d| d["enforcement"]["os_enforced"] = "false".into());
    refused_after(|d| d["enforcement"]["caveats"] = json!(["ok", 7]));
    refused_after(|d| d["enforcement"]["writable_roots"] = json!("/repo"));
    refused_after(|d| {
        d["enforcement"]
            .as_object_mut()
            .unwrap()
            .remove("mechanism");
    });
    refused_after(|d| d["enforcement"]["extra"] = true.into());
    refused_after(|d| {
        d.as_object_mut().unwrap().remove("enforcement");
    });
    refused_after(|d| d["enforcement"] = Value::Null);
}

#[test]
fn tampered_launch_members_and_policy_are_refused() {
    refused_after(|d| d["launch"]["max_turns"] = 0.into());
    refused_after(|d| d["launch"]["max_turns"] = "3".into());
    refused_after(|d| d["launch"]["max_turns"] = (-3).into());
    refused_after(|d| d["launch"]["max_turns"] = json!(3.5));
    refused_after(|d| d["launch"]["max_turns"] = Value::Null);
    refused_after(|d| d["launch"]["stdin"] = "live".into());
    refused_after(|d| d["launch"]["stdin"] = "pipe-once".into());
    refused_after(|d| d["launch"]["reasoning_effort"] = "max".into());
    refused_after(|d| d["launch"]["network"] = "true".into());
    refused_after(|d| d["launch"]["extra"] = 1.into());
    refused_after(|d| d["permission"] = "bogus".into());
    refused_after(|d| d["permission"] = "read_only".into());
    refused_after(|d| d["policy"] = "public-task-v3".into());
    refused_after(|d| d["policy"] = "first-public-task-v1".into());
    refused_after(|d| {
        d.as_object_mut().unwrap().remove("launch");
    });
}

#[test]
fn a_legacy_policy_with_v2_members_or_a_v2_policy_without_them_is_refused() {
    let mut legacy = json_of(&legacy_metadata());
    legacy["launch"] =
        json!({"max_turns": null, "reasoning_effort": null, "network": null, "stdin": "live"});
    assert_eq!(decode_metadata(&reencode(&legacy)), Err(InvalidIntent));
    // The unrestricted v2 envelope for the legacy shape is non-canonical: strip the model that
    // made the launch v2 and the document is the legacy launch in a v2 envelope.
    let with_model = Shape {
        model: Some("m"),
        ..Shape::live(Freedom::Unrestricted)
    };
    let mut envelope = json_of(&metadata(Some(with_model.launch())));
    envelope["model"] = Value::Null;
    assert_eq!(decode_metadata(&reencode(&envelope)), Err(InvalidIntent));
}

#[test]
fn reordered_or_padded_metadata_bytes_are_not_canonical() {
    let bytes = encode_metadata(&metadata(Some(Shape::live(Freedom::ReadOnly).launch()))).unwrap();
    let mut padded = bytes.clone();
    padded.insert(0, b' ');
    assert_eq!(decode_metadata(&padded), Err(InvalidIntent));
    let text = String::from_utf8(bytes).unwrap();
    let pretty =
        serde_json::to_string_pretty(&serde_json::from_str::<Value>(&text).unwrap()).unwrap();
    assert_eq!(decode_metadata(pretty.as_bytes()), Err(InvalidIntent));
}

fn declared_intent(
    shape: &Shape,
) -> (
    PreparedRequest,
    hf_domain::task_runtime::ProductionInvitation,
) {
    declared_request(&shape.options(), shape.shape)
}
fn declared_intent_with_policy(
    shape: &Shape,
    policy: ClaudePromptPolicy,
) -> (
    PreparedRequest,
    hf_domain::task_runtime::ProductionInvitation,
) {
    declared_request_with_policy(&shape.options(), shape.shape, policy)
}
fn create_for(
    v: &hf_domain::task_runtime::ProductionInvitation,
    launch: Option<hf_interfaces::task_runtime::LaunchMetadata>,
) -> LaunchIntentCreate {
    intent_for(v, &metadata_for(v, launch))
}

#[test]
fn metadata_must_state_exactly_the_launch_the_declaration_binds() {
    let shape = Shape::capped(Freedom::Publish, StdinShape::Positional);
    let (request, v) = declared_intent(&shape);
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };
    let good = create_for(&v, Some(shape.launch()));
    assert!(InitialIntentValidator::validate(&validator, &request, &good).is_ok());
    let other = |s: Shape| create_for(&v, Some(s.launch()));
    for wrong in [
        other(Shape::capped(Freedom::ReadOnly, StdinShape::Positional)),
        other(Shape::capped(Freedom::Publish, StdinShape::PipeOnce)),
        other(Shape {
            cap: Some(4),
            ..Shape::capped(Freedom::Publish, StdinShape::Positional)
        }),
        other(Shape {
            model: Some("m"),
            ..Shape::capped(Freedom::Publish, StdinShape::Positional)
        }),
        other(Shape {
            network: Some(true),
            ..Shape::capped(Freedom::Publish, StdinShape::Positional)
        }),
        other(Shape {
            effort: Some(ReasoningEffort::Low),
            ..Shape::capped(Freedom::Publish, StdinShape::Positional)
        }),
        create_for(&v, None),
    ] {
        assert_eq!(
            InitialIntentValidator::validate(&validator, &request, &wrong),
            Err(InvalidIntent)
        );
    }
}

#[test]
fn validator_binds_policy_independently_of_an_identical_pipe_once_shape() {
    let shape = Shape::capped(Freedom::WriteInRepo, StdinShape::PipeOnce);
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };

    let (linux_request, linux_invitation) =
        declared_intent_with_policy(&shape, ClaudePromptPolicy::LinuxStdin);
    let mac_metadata = create_for(&linux_invitation, Some(shape.launch()));
    assert_eq!(
        InitialIntentValidator::validate(&validator, &linux_request, &mac_metadata),
        Err(InvalidIntent),
        "Linux declaration must reject RecordedMac metadata"
    );

    let (mac_request, mac_invitation) =
        declared_intent_with_policy(&shape, ClaudePromptPolicy::RecordedMac);
    let mut linux_launch = shape.launch();
    linux_launch.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    let linux_metadata = create_for(&mac_invitation, Some(linux_launch));
    assert_eq!(
        InitialIntentValidator::validate(&validator, &mac_request, &linux_metadata),
        Err(InvalidIntent),
        "RecordedMac declaration must reject Linux metadata"
    );
}

#[test]
fn linux_policy_requires_metadata_even_for_legacy_options_and_live_shape() {
    let shape = Shape::live(Freedom::Unrestricted);
    let (request, invitation) = declared_intent_with_policy(&shape, ClaudePromptPolicy::LinuxStdin);
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };
    let mut linux_launch = shape.launch();
    linux_launch.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    let create = create_for(&invitation, Some(linux_launch));
    assert!(InitialIntentValidator::validate(&validator, &request, &create).is_ok());
    let document: Value = serde_json::from_slice(&create.metadata).unwrap();
    assert_eq!(document["launch"]["stdin"], "live");
    assert_eq!(
        document["launch"]["prompt_policy"],
        "claude-prompt-linux-stdin-v1"
    );

    let missing = create_for(&invitation, None);
    assert_eq!(
        InitialIntentValidator::validate(&validator, &request, &missing),
        Err(InvalidIntent)
    );
}

#[test]
fn a_declared_shape_needs_the_port_validator_and_legacy_needs_no_metadata_launch() {
    let shape = Shape::capped(Freedom::WriteInRepo, StdinShape::PipeOnce);
    let (request, v) = declared_intent(&shape);
    let create = create_for(&v, Some(shape.launch()));
    // The validator without a digest port cannot verify a v2 declaration.
    assert_eq!(
        InitialIntentValidator::validate(&CanonicalLaunchValidator, &request, &create),
        Err(InvalidIntent)
    );

    let mut legacy = invitation();
    legacy.configuration_digest =
        hf_interfaces::task_runtime::declaration_configuration_digest(Required);
    let bytes = hf_interfaces::task_runtime::encode_declared_invitation(&legacy, Required).unwrap();
    let legacy_request = PreparedRequest {
        payload: bytes,
        ..declared_intent(&Shape::live(Freedom::Unrestricted)).0
    };
    let none = create_for(&legacy, None);
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };
    assert!(
        InitialIntentValidator::validate(&CanonicalLaunchValidator, &legacy_request, &none).is_ok()
    );
    assert!(InitialIntentValidator::validate(&validator, &legacy_request, &none).is_ok());
    // A legacy declaration with a v2 launch in the metadata, and a v2 declaration with none, disagree.
    let with_launch = create_for(
        &legacy,
        Some(Shape::capped(Freedom::Publish, StdinShape::Positional).launch()),
    );
    assert_eq!(
        InitialIntentValidator::validate(&validator, &legacy_request, &with_launch),
        Err(InvalidIntent)
    );
}

#[test]
fn the_positional_prompt_never_appears_in_metadata() {
    let prompt = "UNIQUE-POSITIONAL-PROMPT-7c1e";
    let shape = Shape::capped(Freedom::WriteInRepo, StdinShape::Positional);
    let bytes = encode_metadata(&metadata(Some(shape.launch()))).unwrap();
    assert!(!String::from_utf8(bytes).unwrap().contains(prompt));
    let (request, v) = declared_intent(&shape);
    assert!(!String::from_utf8_lossy(&request.payload).contains(prompt));
    assert_eq!(v.prompt_digest, digest());
}
