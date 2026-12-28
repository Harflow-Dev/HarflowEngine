#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "launch_support/mod.rs"]
mod support;

use hf_application::{
    task_lifecycle::InitialProjectionFacts,
    task_runtime::{
        InitialIntentValidator, RuntimeParticipantDecoder, SpawnProjectionFacts,
        SpawnProjectionValidator,
    },
};
use hf_domain::{
    launch_options::{Freedom, LaunchBackend, LaunchOptions, ReasoningEffort, StdinShape, TurnCap},
    ownership::{OwnerClaim, PreparedRequest},
    task_runtime::{
        BackgroundRequirement::{Incidental, Required},
        LaunchIntent, WriterBootstrap,
    },
};
use hf_interfaces::task_runtime::*;
use support::*;

fn declaration() -> DeclaredLaunch {
    DeclaredLaunch {
        requirement: Required,
        launch: LaunchOptions::legacy(),
        shape: StdinShape::Positional,
        backend: LaunchBackend::Codex,
    }
}

#[test]
fn configuration_bytes_and_policy_are_pinned() {
    for (freedom, field, policy) in [
        (
            Freedom::ReadOnly,
            &b"\0\0\0\x09read_only"[..],
            "public-task-v2/codex/read_only/required",
        ),
        (
            Freedom::WriteInRepo,
            &b"\0\0\0\x0dwrite_in_repo"[..],
            "public-task-v2/codex/write_in_repo/required",
        ),
        (
            Freedom::Publish,
            &b"\0\0\0\x07publish"[..],
            "public-task-v2/codex/publish/required",
        ),
        (
            Freedom::Unrestricted,
            &b"\0\0\0\x0cunrestricted"[..],
            "public-task-v2/codex/unrestricted/required",
        ),
    ] {
        for (shape, transport) in [
            (StdinShape::Positional, &b"\0\0\0\x0apositional"[..]),
            (StdinShape::PipeOnce, &b"\0\0\0\x09pipe_once"[..]),
        ] {
            for full in [false, true] {
                let mut declared = declaration();
                declared.shape = shape;
                declared.launch.freedom = freedom;
                let options: &[u8] = if full {
                    declared.launch.model = Some("m".into());
                    declared.launch.reasoning_effort = Some(ReasoningEffort::High);
                    declared.launch.network = Some(false);
                    b"\x01\0\0\0\x01m\0\0\0\x04high\0\0\0\x05false"
                } else {
                    b"\0\0\0\0\0\0\0\0\0\0\0\0\0"
                };
                let bytes = [
                    &b"public-task-v2/codex/background-declaration-v1/"[..],
                    field,
                    transport,
                    b"\0\0\0\0",
                    options,
                    b"\0\0\0\x08required",
                ]
                .concat();
                assert_eq!(declared_configuration(&declared).unwrap(), bytes);
                assert_eq!(decode_declared_configuration(&bytes).unwrap(), declared);
                assert_eq!(declared.policy(), policy);
                let mut extra = bytes;
                extra.extend(b"\0\0\0\x1cclaude-prompt-linux-stdin-v1");
                assert!(decode_declared_configuration(&extra).is_err());
            }
        }
    }
}

#[test]
fn codex_shape_and_session_refusals() {
    for invalid in [
        DeclaredLaunch {
            shape: StdinShape::Live,
            ..declaration()
        },
        DeclaredLaunch {
            requirement: Incidental,
            ..declaration()
        },
        DeclaredLaunch {
            launch: LaunchOptions {
                max_turns: TurnCap::new(1),
                ..LaunchOptions::legacy()
            },
            ..declaration()
        },
    ] {
        assert!(declared_configuration(&invalid).is_err());
    }
    let mut v = invitation();
    v.configuration_digest = configuration_digest(&FakeDigest, &declaration()).unwrap();
    assert!(encode_declared_launch(&FakeDigest, &v, &declaration()).is_err());
    let legacy = legacy_invitation();
    let bare = encode_invitation(&legacy).unwrap();
    let empty = empty_session(bare);
    assert!(decode_invitation(&empty).is_err());
    assert!(decode_production_invitation(&empty).is_err());
    let mut claude = invitation();
    claude.configuration_digest = declaration_configuration_digest(Required);
    let bytes = encode_declared_invitation(&claude, Required).unwrap();
    let config_len = u64::from_be_bytes(bytes[5..13].try_into().unwrap()) as usize;
    let nested_size = 13 + config_len;
    let nested = empty_session(bytes[nested_size + 8..].to_vec());
    let mut changed = bytes[..nested_size].to_vec();
    changed.extend((nested.len() as u64).to_be_bytes());
    changed.extend(nested);
    assert!(decode_production_invitation(&changed).is_err());
}

fn empty_session(mut bytes: Vec<u8>) -> Vec<u8> {
    let mut at = 5;
    for _ in 0..6 {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        at += 4 + len;
    }
    assert_eq!(&bytes[at..at + 4], b"\0\0\0\x24");
    bytes.splice(at..at + 40, [0; 4]);
    bytes
}

fn fixture() -> (WriterBootstrap, LaunchIntent, InitialLaunchMetadata) {
    let declared = declaration();
    let mut v = invitation();
    v.session = None;
    v.configuration_digest = configuration_digest(&FakeDigest, &declared).unwrap();
    let mut launch = Shape::live(Freedom::Unrestricted).launch();
    launch.shape = declared.shape;
    launch.backend = declared.backend;
    let metadata = metadata_for(&v, Some(launch));
    let payload = encode_declared_launch(&FakeDigest, &v, &declared).unwrap();
    let preparation = PreparedRequest {
        operation: v.binding.operation.clone(),
        session: v.ownership_session.clone(),
        reservation: v.reservation.clone(),
        attempt: v.binding.attempt.clone(),
        generation: v.binding.generation.clone(),
        digest: digest(),
        payload,
    };
    let intent = LaunchIntent {
        binding: v.binding.clone(),
        preparation_digest: preparation.digest.clone(),
        preparation,
        create: intent_for(&v, &metadata),
    };
    let owner = OwnerClaim {
        owner: id(7),
        nonce: id(8),
        process: v.caller.clone(),
    };
    let writer =
        hf_domain::process::ProcessIdentity::new(8000, 1, 0, v.caller.boot_uuid().into()).unwrap();
    (
        WriterBootstrap {
            root: "/workspace/state".into(),
            invitation: v,
            owner,
            writer,
        },
        intent,
        metadata,
    )
}

#[test]
fn codex_metadata_bootstrap_and_participants_round_trip() {
    let (bootstrap, intent, mut metadata) = fixture();
    let payload = &intent.preparation.payload;
    let bytes = encode_writer_bootstrap_prepared_with(&FakeDigest, &bootstrap, payload).unwrap();
    assert_eq!(
        decode_writer_bootstrap_prepared_with(&FakeDigest, &bytes).unwrap(),
        (bootstrap.clone(), payload.clone())
    );
    assert!(encode_writer_bootstrap(&bootstrap).is_err());
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };
    assert_eq!(
        validator.participants(&intent.preparation).unwrap(),
        vec![bootstrap.invitation.dispatcher]
    );
    assert_eq!(validator.backend(&intent.create), Ok("codex"));
    assert_eq!(decode_metadata(&intent.create.metadata).unwrap(), metadata);
    let encoded = std::str::from_utf8(&intent.create.metadata).unwrap();
    assert!(encoded.contains(r#""backend":"codex""#));
    assert!(encoded.contains(r#""session":null"#));
    assert!(!encoded.contains(r#""prompt_policy""#));
    metadata.session = Some(cli_session());
    assert!(encode_metadata(&metadata).is_err());
    metadata.launch = None;
    let mut crossed = intent.create;
    crossed.metadata = encode_metadata(&metadata).unwrap();
    assert!(InitialIntentValidator::validate(&validator, &intent.preparation, &crossed).is_err());
    metadata.session = None;
    assert!(encode_metadata(&metadata).is_err());
}

#[test]
fn spawn_requires_the_metadata_backend_and_session() {
    let (bootstrap, intent, metadata) = fixture();
    let validator = LaunchValidator {
        digest: &FakeDigest,
    };
    let initial = InitialProjectionFacts {
        task: &metadata.task,
        backend: "codex",
        repo_path: &metadata.repo,
        session_id: None,
        status: "running",
        started_at: &metadata.created_at,
        title: metadata.title.as_deref(),
        model: metadata.model.as_deref(),
        continuation_of: None,
        chain_root: None,
    };
    let mut facts = SpawnProjectionFacts {
        initial,
        child: &bootstrap.writer,
    };
    let (header, status) = spawn_projection_for(&facts.initial, metadata.launch.as_ref()).unwrap();
    assert!(
        SpawnProjectionValidator::validate(
            &validator,
            &intent,
            &facts,
            &header,
            &status,
            &intent.create.prompt
        )
        .is_ok()
    );
    facts.initial.backend = "claude";
    assert!(
        SpawnProjectionValidator::validate(
            &validator,
            &intent,
            &facts,
            &header,
            &status,
            &intent.create.prompt
        )
        .is_err()
    );
    facts.initial.backend = "codex";
    let session = cli_session();
    facts.initial.session_id = Some(session.as_str());
    assert!(
        SpawnProjectionValidator::validate(
            &validator,
            &intent,
            &facts,
            &header,
            &status,
            &intent.create.prompt
        )
        .is_err()
    );
}

#[test]
fn projection_preflight_reserves_space_for_the_session() {
    let (_, _, baseline) = fixture();
    let project = |length| {
        let mut metadata = baseline.clone();
        metadata.launch.as_mut().unwrap().enforcement.writable_roots =
            vec![format!("/{}", "a".repeat(length))];
        let bytes = encode_metadata(&metadata)?;
        preflight_projections(&metadata, &bytes)
    };
    let mut low = 0;
    let mut high = 15_000;
    assert!(project(low).is_ok());
    assert!(project(high).is_err());
    while high - low > 1 {
        let mid = (low + high) / 2;
        if project(mid).is_ok() {
            low = mid;
        } else {
            high = mid;
        }
    }
    assert!(project(low).is_ok());
    assert!(project(low + 1).is_err());

    let mut metadata = baseline;
    metadata.launch.as_mut().unwrap().enforcement.writable_roots =
        vec![format!("/{}", "a".repeat(low + 1))];
    let bytes = encode_metadata(&metadata).unwrap();
    let facts = InitialProjectionFacts {
        task: &metadata.task,
        backend: "codex",
        repo_path: &metadata.repo,
        session_id: None,
        status: "cancelled",
        started_at: "9999-12-31T23:59:59.999999+00:00",
        title: metadata.title.as_deref(),
        model: metadata.model.as_deref(),
        continuation_of: None,
        chain_root: None,
    };
    assert!(
        terminal_projection_with_intent(
            &hf_application::task_runtime::TerminalProjectionFacts {
                initial: facts,
                exit_code: i64::MIN,
                finished_at: "9999-12-31T23:59:59.999999+00:00",
                output_drained: true,
                launch_metadata: Some(&bytes),
            },
            Some(&hf_domain::task_lifecycle::CancelIntent {
                sequence: 1,
                reason: "user_requested".into(),
                accepted_at: "9999-12-31T23:59:59.999999+00:00".into(),
            }),
            None,
        )
        .is_ok()
    );
}

#[test]
fn session_publication_checks_both_projections_against_the_launch() {
    use hf_application::task_lifecycle::SessionProjectionValidator;
    let (_, mut intent, metadata) = fixture();
    let session = cli_session();
    let facts = InitialProjectionFacts {
        task: &metadata.task,
        backend: "codex",
        repo_path: &metadata.repo,
        session_id: Some(session.as_str()),
        status: "running",
        started_at: &metadata.created_at,
        title: metadata.title.as_deref(),
        model: metadata.model.as_deref(),
        continuation_of: None,
        chain_root: None,
    };
    let (header, status) = spawn_projection_for(&facts, metadata.launch.as_ref()).unwrap();
    let validator = CanonicalSessionProjection;
    assert!(
        validator
            .validate(&intent, &facts, &header, &status)
            .is_ok()
    );
    assert!(validator.validate(&intent, &facts, b"{}", &status).is_err());
    assert!(validator.validate(&intent, &facts, &header, b"{}").is_err());

    let mut claude = metadata.clone();
    claude.launch = None;
    claude.session = Some(session.clone());
    intent.create.metadata = encode_metadata(&claude).unwrap();
    let facts = InitialProjectionFacts {
        backend: "claude",
        ..facts
    };
    let (header, status) = spawn_projection_for(&facts, None).unwrap();
    assert!(
        validator
            .validate(&intent, &facts, &header, &status)
            .is_err()
    );
}
