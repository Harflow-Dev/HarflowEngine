//! Production declaration namespace. Fixture HFTI v3 is never admitted here.
use super::invitation::{Reader, number};
use super::{decode_invitation, encode_invitation};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    ownership::Digest,
    task_runtime::{BackgroundRequirement, ProductionInvitation},
};
pub const INCIDENTAL_IDLE_MILLIS: u64 = 600_000;
pub struct DecodedInvitation {
    pub invitation: ProductionInvitation,
    pub requirement: Option<BackgroundRequirement>,
}
pub fn declaration_configuration(requirement: BackgroundRequirement) -> Vec<u8> {
    match requirement {
        BackgroundRequirement::Required => {
            b"first-public-task-v1/claude/unrestricted/background-declaration-v1/required".to_vec()
        }
        BackgroundRequirement::Incidental => {
            b"first-public-task-v1/claude/unrestricted/background-declaration-v1/incidental/600000"
                .to_vec()
        }
    }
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
    let config = declaration_configuration(requirement);
    let nested = encode_invitation(v)?;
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
pub fn decode_production_invitation(bytes: &[u8]) -> Result<DecodedInvitation, InvalidIntent> {
    if bytes.starts_with(b"HFTI\x02") {
        let invitation = decode_invitation(bytes)?;
        // A declared configuration cannot be stripped down to historical v2.
        if invitation.configuration_digest.as_str()
            != "6e02a7850e357be797b783eaadf7344fd5bb97ddcba2891452a58aa23d688e11"
        {
            return Err(InvalidIntent);
        }
        return Ok(DecodedInvitation {
            invitation,
            requirement: None,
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
    let config = r.take(size)?;
    let requirement = [
        BackgroundRequirement::Required,
        BackgroundRequirement::Incidental,
    ]
    .into_iter()
    .find(|requirement| config == declaration_configuration(*requirement))
    .ok_or(InvalidIntent)?;
    let size = usize::try_from(r.number()?).map_err(|_| InvalidIntent)?;
    let invitation = decode_invitation(r.take(size)?)?;
    if r.at != bytes.len() || encode_declared_invitation(&invitation, requirement)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(DecodedInvitation {
        invitation,
        requirement: Some(requirement),
    })
}
