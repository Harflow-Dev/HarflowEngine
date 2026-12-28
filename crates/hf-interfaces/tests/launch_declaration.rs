#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The declared launch configuration: legacy bytes and digests pinned unchanged, a v2 round trip,
//! strict decoding and the nested invitation policy it names.
#[path = "launch_support/mod.rs"]
mod support;

use hf_domain::{
    launch_options::{
        ClaudePromptPolicy, Freedom, LaunchOptions, ReasoningEffort, StdinShape, TurnCap,
    },
    task_runtime::BackgroundRequirement::{self, Incidental, Required},
};
use hf_interfaces::task_runtime::{
    DeclaredLaunch, declaration_configuration, declaration_configuration_digest,
    declared_configuration, decode_declared_configuration, decode_production_invitation,
    encode_declared_invitation, encode_invitation,
};
use support::*;

/// SHA-256 of bytes the base commit (2857e97) wrote for the same inputs.
const BASE_INVITATION_V2: &str = "59556da58d8a08a8994d72e24bbfc9ea9167a285200c9e01d3a5ce32654f134b";
const BASE_DECLARED_REQUIRED: &str =
    "ddce82480a198d38be242c1391afcde85e09c1e0daa83446da49f3d65c09361b";
const BASE_DECLARED_INCIDENTAL: &str =
    "29f74fcf6f060675191010f04f638fa2764f817fbe6bb24bea7a40540de76c3f";

fn declared(
    freedom: Freedom,
    shape: StdinShape,
    requirement: BackgroundRequirement,
) -> DeclaredLaunch {
    let capped = !shape.is_live();
    DeclaredLaunch {
        requirement,
        launch: LaunchOptions {
            freedom,
            max_turns: capped.then(|| TurnCap::new(3).unwrap()),
            model: None,
            reasoning_effort: None,
            network: None,
        },
        shape,
        backend: hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
    }
}
#[test]
fn legacy_configuration_bytes_and_digests_are_pinned() {
    assert_eq!(
        declaration_configuration(Required),
        b"first-public-task-v1/claude/unrestricted/background-declaration-v1/required"
    );
    assert_eq!(
        declaration_configuration(Incidental),
        b"first-public-task-v1/claude/unrestricted/background-declaration-v1/incidental/600000"
    );
    // The hard-coded constants are the SHA-256 of those exact bytes.
    for requirement in [Required, Incidental] {
        assert_eq!(
            declaration_configuration_digest(requirement).as_str(),
            sha256_hex(&declaration_configuration(requirement))
        );
    }
    assert_eq!(
        declaration_configuration_digest(Required).as_str(),
        "5dbd999d8a22362a5847fc8265ae44d3e91e14733950a0627fd7dec8b2960c1b"
    );
    assert_eq!(
        declaration_configuration_digest(Incidental).as_str(),
        "c1853a8fc93644d4205ebaf32d42c3dfebd67d9ea1ea940a52140b0326101c1b"
    );
    // The generic path agrees for the legacy declaration.
    for requirement in [Required, Incidental] {
        let legacy = DeclaredLaunch::legacy(requirement);
        assert!(legacy.is_legacy());
        assert_eq!(
            declared_configuration(&legacy).unwrap(),
            declaration_configuration(requirement)
        );
        assert_eq!(
            decode_declared_configuration(&declaration_configuration(requirement)).unwrap(),
            legacy
        );
    }
}

#[test]
fn legacy_invitation_bytes_are_unchanged_from_the_base_commit() {
    let v2 = encode_invitation(&legacy_invitation()).unwrap();
    assert_eq!(sha256_hex(&v2), BASE_INVITATION_V2);
    for (requirement, expected) in [
        (Required, BASE_DECLARED_REQUIRED),
        (Incidental, BASE_DECLARED_INCIDENTAL),
    ] {
        let mut invitation = invitation();
        invitation.configuration_digest = declaration_configuration_digest(requirement);
        let bytes = encode_declared_invitation(&invitation, requirement).unwrap();
        assert_eq!(sha256_hex(&bytes), expected, "{requirement:?}");
        let decoded = decode_production_invitation(&bytes).unwrap();
        assert!(decoded.declared().unwrap().is_legacy());
        assert_eq!(decoded.invitation, invitation);
    }
}

#[test]
fn every_v2_declaration_round_trips_through_its_bytes() {
    for freedom in Freedom::ALL {
        for shape in [
            StdinShape::Live,
            StdinShape::Positional,
            StdinShape::PipeOnce,
        ] {
            for requirement in [Required, Incidental] {
                let value = declared(freedom, shape, requirement);
                if value.is_legacy() {
                    continue;
                }
                let bytes = declared_configuration(&value).unwrap();
                assert!(bytes.starts_with(b"public-task-v2/claude/background-declaration-v1/"));
                assert_eq!(
                    decode_declared_configuration(&bytes).unwrap(),
                    value,
                    "{freedom:?} {shape:?}"
                );
            }
        }
    }
    let full = DeclaredLaunch {
        requirement: Incidental,
        launch: LaunchOptions {
            freedom: Freedom::Publish,
            max_turns: TurnCap::new(i128::from(i64::MAX)),
            model: Some("claude-\u{e9}-\"q\"".into()),
            reasoning_effort: Some(ReasoningEffort::Xhigh),
            network: Some(true),
        },
        shape: StdinShape::PipeOnce,
        backend: hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
    };
    assert_eq!(
        decode_declared_configuration(&declared_configuration(&full).unwrap()).unwrap(),
        full
    );
}

#[test]
fn linux_policy_is_an_explicit_canonical_declaration_extension() {
    let mut value = declared(Freedom::WriteInRepo, StdinShape::PipeOnce, Required);
    value.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    let bytes = declared_configuration(&value).unwrap();
    assert!(bytes.ends_with(b"\0\0\0\x1cclaude-prompt-linux-stdin-v1"));
    assert_eq!(decode_declared_configuration(&bytes).unwrap(), value);
    assert_eq!(
        value.policy(),
        "public-task-v2/write_in_repo/required/claude-prompt-linux-stdin-v1"
    );

    let mut positional = declared(Freedom::WriteInRepo, StdinShape::Positional, Required);
    positional.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    assert!(declared_configuration(&positional).is_err());
}

#[test]
fn model_presence_distinguishes_absent_from_empty() {
    let mut absent = declared(Freedom::Publish, StdinShape::Live, Required);
    let mut empty = absent.clone();
    empty.launch.model = Some(String::new());
    absent.launch.model = None;
    let (a, e) = (
        declared_configuration(&absent).unwrap(),
        declared_configuration(&empty).unwrap(),
    );
    assert_ne!(a, e);
    assert_eq!(
        decode_declared_configuration(&a).unwrap().launch.model,
        None
    );
    assert_eq!(
        decode_declared_configuration(&e)
            .unwrap()
            .launch
            .model
            .as_deref(),
        Some("")
    );
}

#[test]
fn the_nested_policy_names_the_freedom_and_the_requirement() {
    assert_eq!(
        DeclaredLaunch::legacy(Required).policy(),
        "first-public-task-v1/unrestricted/incidental"
    );
    for (freedom, requirement, policy) in [
        (
            Freedom::Publish,
            Required,
            "public-task-v2/publish/required",
        ),
        (
            Freedom::ReadOnly,
            Incidental,
            "public-task-v2/read_only/incidental",
        ),
        (
            Freedom::Unrestricted,
            Required,
            "public-task-v2/unrestricted/required",
        ),
    ] {
        assert_eq!(
            declared(freedom, StdinShape::Positional, requirement).policy(),
            policy
        );
    }
    // Unrestricted with a model is not legacy: the v2 policy applies.
    let mut with_model = declared(Freedom::Unrestricted, StdinShape::Live, Required);
    with_model.launch.model = Some("m".into());
    assert!(!with_model.is_legacy());
    assert_eq!(with_model.policy(), "public-task-v2/unrestricted/required");
}
