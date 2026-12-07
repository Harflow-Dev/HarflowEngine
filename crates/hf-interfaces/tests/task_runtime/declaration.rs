#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{digest, invitation, request};
use hf_application::task_runtime::RuntimeParticipantDecoder;
use hf_domain::{ownership::Digest, task_runtime::BackgroundRequirement};
use hf_interfaces::task_runtime::{
    CanonicalLaunchValidator, declaration_configuration, declaration_configuration_digest,
    decode_production_invitation, encode_declared_invitation, encode_invitation,
};

#[test]
fn parser_defaults_required_and_accepts_only_exact_values() {
    use hf_interfaces::ctl::cli::{Parsed, parse_ctl};
    let run = |extra: &[&str]| {
        let mut args = vec![
            "run",
            "--backend",
            "claude",
            "--freedom",
            "unrestricted",
            "--repo",
            "/workspace/repo",
            "--prompt",
            "hello",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        args.extend(extra.iter().map(|value| (*value).to_owned()));
        parse_ctl(&args, true)
    };
    let Parsed::Run { request, .. } = run(&[]).unwrap() else {
        panic!("run parsed")
    };
    assert_eq!(
        request.background_requirement,
        BackgroundRequirement::Required
    );
    let Parsed::Run { request, .. } = run(&["--background-requirement=incidental"]).unwrap() else {
        panic!("run parsed")
    };
    assert_eq!(
        request.background_requirement,
        BackgroundRequirement::Incidental
    );
    assert!(run(&["--background-requirement", "Incidental"]).is_err());
    assert!(
        run(&[
            "--background-requirement",
            "required",
            "--background-requirement=required"
        ])
        .is_err()
    );
    assert!(run(&["--background-requirement", "--prompt"]).is_err());
}

#[test]
fn v4_codec_binds_declaration_and_v2_remains_unknown() {
    use BackgroundRequirement::{Incidental, Required};
    let mut declared = invitation();
    declared.configuration_digest = declaration_configuration_digest(Incidental);
    let bytes = encode_declared_invitation(&declared, Incidental).unwrap();
    assert_eq!(&bytes[..5], b"HFTI\x04");
    let decoded = decode_production_invitation(&bytes).unwrap();
    assert_eq!(decoded.invitation, declared);
    assert_eq!(decoded.requirement, Some(Incidental));
    assert_eq!(
        declaration_configuration(Incidental),
        b"first-public-task-v1/claude/unrestricted/background-declaration-v1/incidental/600000"
    );
    assert_ne!(
        declaration_configuration_digest(Required),
        declaration_configuration_digest(Incidental)
    );
    let mut tampered = bytes.clone();
    let bound = tampered.iter().position(|byte| *byte == b'6').unwrap();
    tampered[bound] = b'7';
    assert!(decode_production_invitation(&tampered).is_err());
    let mut wrong_digest = declared.clone();
    wrong_digest.configuration_digest = digest();
    assert!(encode_declared_invitation(&wrong_digest, Incidental).is_err());
    let mut fixture_v3 = bytes.clone();
    fixture_v3[..5].copy_from_slice(b"HFTI\x03");
    assert!(decode_production_invitation(&fixture_v3).is_err());

    let mut legacy = invitation();
    legacy.configuration_digest =
        Digest::new("6e02a7850e357be797b783eaadf7344fd5bb97ddcba2891452a58aa23d688e11".into())
            .unwrap();
    let legacy_bytes = encode_invitation(&legacy).unwrap();
    let old = decode_production_invitation(&legacy_bytes).unwrap();
    assert_eq!(old.requirement, None);
    assert_eq!(old.invitation, legacy);
    assert_eq!(encode_invitation(&old.invitation).unwrap(), legacy_bytes);

    let downgraded = encode_invitation(&declared).unwrap();
    assert!(decode_production_invitation(&downgraded).is_err());
}

#[test]
fn canonical_participant_inventory_decodes_each_v2_and_v4_record() {
    use BackgroundRequirement::Incidental;
    let legacy = request(&invitation());
    let old = CanonicalLaunchValidator.participants(&legacy).unwrap();
    assert_eq!(old, vec![invitation().dispatcher]);

    let mut declared = invitation();
    declared.configuration_digest = declaration_configuration_digest(Incidental);
    let mut current = request(&declared);
    current.payload = encode_declared_invitation(&declared, Incidental).unwrap();
    let new = CanonicalLaunchValidator.participants(&current).unwrap();
    assert_eq!(new, vec![declared.dispatcher]);
}
