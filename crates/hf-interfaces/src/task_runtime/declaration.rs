//! Production declaration namespace. Fixture HFTI v3 is never admitted here.
use super::invitation::decode_optional;
use super::invitation::{Reader, decode_with_policy, encode_with_policy, number};
use super::launch_config::{DeclaredLaunch, declared_configuration, decode_declared_configuration};
use hf_application::{owner_runtime::DigestPort, task_runtime::InvalidIntent};
use hf_domain::{
    launch_options::{ClaudePromptPolicy, LaunchBackend, LaunchOptions, StdinShape},
    ownership::Digest,
    task_runtime::{BackgroundRequirement, ProductionInvitation},
};
pub const INCIDENTAL_IDLE_MILLIS: u64 = 600_000;
pub struct DecodedInvitation {
    pub invitation: ProductionInvitation,
    pub requirement: Option<BackgroundRequirement>,
    /// Legacy (unrestricted, no options) for historical v2 and legacy-shape declarations.
    pub launch: LaunchOptions,
    pub shape: StdinShape,
    pub backend: LaunchBackend,
}
impl DecodedInvitation {
    pub fn declared(&self) -> Option<DeclaredLaunch> {
        Some(DeclaredLaunch {
            requirement: self.requirement?,
            launch: self.launch.clone(),
            shape: self.shape,
            backend: self.backend,
        })
    }
}
/// The configuration bytes of the legacy (unrestricted, live) declaration.
pub fn declaration_configuration(requirement: BackgroundRequirement) -> Vec<u8> {
    declared_configuration(&DeclaredLaunch::legacy(requirement)).unwrap_or_default()
}
/// SHA-256 of the exact closed configuration bytes, independently checked in tests.
pub fn declaration_configuration_digest(requirement: BackgroundRequirement) -> Digest {
    let bytes = match requirement {
        BackgroundRequirement::Required => [
            0x5d, 0xbd, 0x99, 0x9d, 0x8a, 0x22, 0x36, 0x2a, 0x58, 0x47, 0xfc, 0x82, 0x65, 0xae,
            0x44, 0xd3, 0xe9, 0x1e, 0x14, 0x73, 0x39, 0x50, 0xa0, 0x62, 0x7f, 0xd7, 0xde, 0xc8,
            0xb2, 0x96, 0x0c, 0x1b,
        ],
        BackgroundRequirement::Incidental => [
            0xc1, 0x85, 0x3a, 0x8f, 0xc9, 0x36, 0x44, 0xd4, 0x20, 0x5e, 0xba, 0xf3, 0x2d, 0x42,
            0xc3, 0xdf, 0xeb, 0xd6, 0x7d, 0x9e, 0xa1, 0xea, 0x94, 0x0a, 0x52, 0x14, 0x0b, 0x03,
            0x26, 0x10, 0x1c, 0x1b,
        ],
    };
    Digest::from_sha256_bytes(bytes)
}
pub fn encode_declared_invitation(
    v: &ProductionInvitation,
    requirement: BackgroundRequirement,
) -> Result<Vec<u8>, InvalidIntent> {
    if v.configuration_digest != declaration_configuration_digest(requirement) {
        return Err(InvalidIntent);
    }
    encode_declared(v, &DeclaredLaunch::legacy(requirement))
}
/// A declared invitation of any shape. The configuration digest is the SHA-256 of the exact
/// configuration bytes, computed by the injected port.
pub fn encode_declared_launch(
    digest: &dyn DigestPort,
    v: &ProductionInvitation,
    declared: &DeclaredLaunch,
) -> Result<Vec<u8>, InvalidIntent> {
    if v.configuration_digest != configuration_digest(digest, declared)? {
        return Err(InvalidIntent);
    }
    encode_declared(v, declared)
}
pub fn configuration_digest(
    digest: &dyn DigestPort,
    declared: &DeclaredLaunch,
) -> Result<Digest, InvalidIntent> {
    Ok(digest.digest_parts(&[&declared_configuration(declared)?]))
}
fn encode_declared(
    v: &ProductionInvitation,
    declared: &DeclaredLaunch,
) -> Result<Vec<u8>, InvalidIntent> {
    if v.session.is_some() != declared.backend.chooses_session() {
        return Err(InvalidIntent);
    }
    let config = declared_configuration(declared)?;
    let nested = encode_with_policy(v, &declared.policy())?;
    let mut out = b"HFTI\x04".to_vec();
    number(&mut out, config.len() as u64);
    out.extend(config);
    number(&mut out, nested.len() as u64);
    out.extend(nested);
    if out.len() > 16384 {
        return Err(InvalidIntent);
    }
    Ok(out)
}
/// Historical v2 invitations and declared ones, without a digest port: the legacy
/// configuration's digest is checked against its pinned constant and every other declared
/// shape is refused, because its digest cannot be verified here.
pub fn decode_production_invitation(bytes: &[u8]) -> Result<DecodedInvitation, InvalidIntent> {
    decode_checked(None, bytes)
}
/// As `decode_production_invitation`, verifying a declared configuration digest with the port.
pub fn decode_production_invitation_with(
    digest: &dyn DigestPort,
    bytes: &[u8],
) -> Result<DecodedInvitation, InvalidIntent> {
    decode_checked(Some(digest), bytes)
}
pub(super) fn decode_checked(
    digest: Option<&dyn DigestPort>,
    bytes: &[u8],
) -> Result<DecodedInvitation, InvalidIntent> {
    let decoded = decode_unchecked(bytes)?;
    if decoded.invitation.session.is_some() != decoded.backend.chooses_session() {
        return Err(InvalidIntent);
    }
    let Some(declared) = decoded.declared() else {
        return Ok(decoded);
    };
    let pinned = declared
        .is_legacy()
        .then(|| declaration_configuration_digest(declared.requirement));
    let computed = digest
        .map(|port| configuration_digest(port, &declared))
        .transpose()?;
    // Both must agree for the legacy shape; any other shape needs the port.
    let expected = computed.clone().or(pinned.clone()).ok_or(InvalidIntent)?;
    if decoded.invitation.configuration_digest != expected
        || pinned.is_some_and(|pinned| pinned != expected)
    {
        return Err(InvalidIntent);
    }
    Ok(decoded)
}
fn decode_unchecked(bytes: &[u8]) -> Result<DecodedInvitation, InvalidIntent> {
    if bytes.starts_with(b"HFTI\x02") {
        let invitation = decode_optional(bytes)?;
        // A declared configuration cannot be stripped down to historical v2.
        if invitation.configuration_digest.as_str()
            != "6e02a7850e357be797b783eaadf7344fd5bb97ddcba2891452a58aa23d688e11"
        {
            return Err(InvalidIntent);
        }
        return Ok(DecodedInvitation {
            invitation,
            requirement: None,
            launch: LaunchOptions::legacy(),
            shape: StdinShape::Live,
            backend: LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
        });
    }
    if bytes.len() > 16384 {
        return Err(InvalidIntent);
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(5)? != b"HFTI\x04" {
        return Err(InvalidIntent);
    }
    let size = usize::try_from(r.number()?).map_err(|_| InvalidIntent)?;
    let declared = decode_declared_configuration(r.take(size)?)?;
    let size = usize::try_from(r.number()?).map_err(|_| InvalidIntent)?;
    let invitation = decode_with_policy(r.take(size)?, &declared.policy())?;
    if r.at != bytes.len() || encode_declared(&invitation, &declared)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(DecodedInvitation {
        invitation,
        requirement: Some(declared.requirement),
        launch: declared.launch,
        shape: declared.shape,
        backend: declared.backend,
    })
}
