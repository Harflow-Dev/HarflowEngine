#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Declared invitations of every shape: the digest binding, the nested policy and strict decoding.
#[path = "launch_support/mod.rs"]
mod support;

use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    launch_options::{ClaudePromptPolicy, Freedom, LaunchOptions, StdinShape, TurnCap},
    ownership::Digest,
    task_runtime::BackgroundRequirement::{self, Incidental, Required},
};
use hf_interfaces::task_runtime::{
    DeclaredLaunch, configuration_digest, declaration_configuration_digest, decode_invitation,
    decode_production_invitation, decode_production_invitation_with, encode_declared_invitation,
    encode_declared_launch, encode_invitation,
};
use support::*;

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
fn v2_invitation(
    value: &DeclaredLaunch,
) -> (hf_domain::task_runtime::ProductionInvitation, Vec<u8>) {
    let mut v = invitation();
    v.configuration_digest = configuration_digest(&FakeDigest, value).unwrap();
    let bytes = encode_declared_launch(&FakeDigest, &v, value).unwrap();
    (v, bytes)
}

#[test]
fn a_v2_invitation_round_trips_and_binds_its_digest() {
    let value = declared(Freedom::Publish, StdinShape::PipeOnce, Incidental);
    let (v, bytes) = v2_invitation(&value);
    let decoded = decode_production_invitation_with(&FakeDigest, &bytes).unwrap();
    assert_eq!(decoded.invitation, v);
    assert_eq!(decoded.declared(), Some(value.clone()));
    assert_eq!(
        (decoded.launch.freedom, decoded.shape),
        (Freedom::Publish, StdinShape::PipeOnce)
    );
    let mut wrong = v.clone();
    wrong.configuration_digest = Digest::new("b".repeat(64)).unwrap();
    assert_eq!(
        encode_declared_launch(&FakeDigest, &wrong, &value),
        Err(InvalidIntent)
    );
    // A digest of another declaration is not accepted for this one.
    let other = declared(Freedom::ReadOnly, StdinShape::PipeOnce, Incidental);
    let mut crossed = v.clone();
    crossed.configuration_digest = configuration_digest(&FakeDigest, &other).unwrap();
    assert_eq!(
        encode_declared_launch(&FakeDigest, &crossed, &value),
        Err(InvalidIntent)
    );
}

#[test]
fn linux_transport_policy_is_bound_by_the_invitation_digest_and_nested_policy() {
    let mut value = declared(Freedom::WriteInRepo, StdinShape::PipeOnce, Required);
    value.backend =
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin);
    let (inv, bytes) = v2_invitation(&value);
    let decoded = decode_production_invitation_with(&FakeDigest, &bytes).unwrap();
    assert_eq!(decoded.invitation, inv);
    assert_eq!(decoded.declared(), Some(value.clone()));
    let (_, nested) = parts(&bytes);
    assert_eq!(nested_policy(&nested), value.policy());
    assert!(value.policy().ends_with("/claude-prompt-linux-stdin-v1"));

    let mut mac = value;
    mac.backend = hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac);
    let mut crossed = inv;
    crossed.configuration_digest = configuration_digest(&FakeDigest, &mac).unwrap();
    assert_eq!(
        encode_declared_launch(&FakeDigest, &crossed, &decoded.declared().unwrap()),
        Err(InvalidIntent)
    );
}

fn nested_policy(nested: &[u8]) -> &str {
    assert_eq!(&nested[..5], b"HFTI\x02");
    let mut fields = &nested[5..];
    // The policy follows seven length-prefixed identity strings.
    for _ in 0..7 {
        let length = u32::from_be_bytes(fields[..4].try_into().unwrap()) as usize;
        fields = &fields[4 + length..];
    }
    let length = u32::from_be_bytes(fields[..4].try_into().unwrap()) as usize;
    std::str::from_utf8(&fields[4..4 + length]).unwrap()
}

/// Splits `HFTI\x04 | u64 config | config | u64 nested | nested`.
fn parts(bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let n = u64::from_be_bytes(bytes[5..13].try_into().unwrap()) as usize;
    let config = bytes[13..13 + n].to_vec();
    let at = 13 + n;
    let m = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    (config, bytes[at + 8..at + 8 + m].to_vec())
}
fn join(config: &[u8], nested: &[u8]) -> Vec<u8> {
    let mut out = b"HFTI\x04".to_vec();
    out.extend((config.len() as u64).to_be_bytes());
    out.extend(config);
    out.extend((nested.len() as u64).to_be_bytes());
    out.extend(nested);
    out
}

#[test]
fn a_nested_policy_from_another_declaration_or_standalone_v2_is_refused() {
    let (_, publish) = v2_invitation(&declared(
        Freedom::Publish,
        StdinShape::Positional,
        Required,
    ));
    let (_, read_only) = v2_invitation(&declared(
        Freedom::ReadOnly,
        StdinShape::Positional,
        Required,
    ));
    let (publish_config, publish_nested) = parts(&publish);
    let (read_only_config, read_only_nested) = parts(&read_only);
    assert!(
        decode_production_invitation_with(&FakeDigest, &join(&publish_config, &publish_nested))
            .is_ok()
    );
    assert_eq!(
        decode_production_invitation_with(&FakeDigest, &join(&read_only_config, &publish_nested))
            .err(),
        Some(InvalidIntent)
    );
    assert_eq!(
        decode_production_invitation_with(&FakeDigest, &join(&publish_config, &read_only_nested))
            .err(),
        Some(InvalidIntent)
    );
    // The standalone HFTI v2 decoder accepts only the legacy policy.
    assert_eq!(decode_invitation(&publish_nested), Err(InvalidIntent));
    // A legacy configuration cannot carry a v2 policy and the reverse.
    let (legacy_config, legacy_nested) = {
        let mut v = invitation();
        v.configuration_digest = declaration_configuration_digest(Required);
        parts(&encode_declared_invitation(&v, Required).unwrap())
    };
    assert_eq!(
        decode_production_invitation_with(&FakeDigest, &join(&legacy_config, &publish_nested))
            .err(),
        Some(InvalidIntent)
    );
    assert_eq!(
        decode_production_invitation_with(&FakeDigest, &join(&publish_config, &legacy_nested))
            .err(),
        Some(InvalidIntent)
    );
}

#[test]
fn trailing_bytes_and_a_historical_v2_with_a_declared_digest_are_refused() {
    let (_, mut bytes) = v2_invitation(&declared(
        Freedom::WriteInRepo,
        StdinShape::Live,
        Incidental,
    ));
    assert!(decode_production_invitation_with(&FakeDigest, &bytes).is_ok());
    bytes.push(0);
    assert_eq!(
        decode_production_invitation_with(&FakeDigest, &bytes).err(),
        Some(InvalidIntent)
    );
    // A standalone HFTI v2 invitation must carry the historical configuration digest.
    let mut stripped = invitation();
    stripped.configuration_digest = declaration_configuration_digest(Required);
    assert_eq!(
        decode_production_invitation(&encode_invitation(&stripped).unwrap()).err(),
        Some(InvalidIntent)
    );
    assert!(
        decode_production_invitation(&encode_invitation(&legacy_invitation()).unwrap()).is_ok()
    );
}

/// A port that hashes differently: a stored digest from another port must not verify.
struct OtherDigest;
impl hf_application::owner_runtime::DigestPort for OtherDigest {
    fn digest_parts(&self, parts: &[&[u8]]) -> Digest {
        let mut all: Vec<&[u8]> = vec![b"other"];
        all.extend_from_slice(parts);
        FakeDigest.digest_parts(&all)
    }
}

#[test]
fn a_v2_shape_is_verified_only_with_the_port_that_computed_its_digest() {
    let value = declared(Freedom::Publish, StdinShape::Positional, Required);
    let (_, bytes) = v2_invitation(&value);
    assert_eq!(
        decode_production_invitation(&bytes).err(),
        Some(InvalidIntent)
    );
    assert_eq!(
        decode_production_invitation_with(&OtherDigest, &bytes).err(),
        Some(InvalidIntent)
    );
    assert!(decode_production_invitation_with(&FakeDigest, &bytes).is_ok());
    // The legacy declaration verifies with or without the real port: its digest is a pinned constant.
    let mut legacy = invitation();
    legacy.configuration_digest = declaration_configuration_digest(Required);
    let bytes = encode_declared_invitation(&legacy, Required).unwrap();
    assert!(decode_production_invitation(&bytes).is_ok());
    assert!(decode_production_invitation_with(&FakeDigest, &bytes).is_ok());
    // A port that disagrees with the pinned constant refuses even the legacy shape.
    assert_eq!(
        decode_production_invitation_with(&OtherDigest, &bytes).err(),
        Some(InvalidIntent)
    );
}
