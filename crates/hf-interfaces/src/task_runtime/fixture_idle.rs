//! Explicit fixture admission. The production decoder remains HFTI v2 only.
use super::invitation::{Reader, number};
use super::metadata::{decode_metadata, participants, validate_initial, validate_spawn};
use super::{decode_invitation, encode_invitation};
use hf_application::task_runtime::*;
use hf_domain::{owner_policy::Requirement, ownership::PreparedRequest, task_runtime::*};

pub fn fixture_idle_configuration(policy: FixtureIdlePolicy) -> Result<Vec<u8>, InvalidIntent> {
    if policy.idle_millis == 0 || policy.idle_millis > 21_600_000 {
        return Err(InvalidIntent);
    }
    let mut bytes = b"fixture-background-idle-v1/claude/unrestricted".to_vec();
    bytes.push(match policy.requirement {
        Requirement::Required => 1,
        Requirement::Incidental => 2,
        Requirement::Unknown => return Err(InvalidIntent),
    });
    number(&mut bytes, policy.idle_millis);
    Ok(bytes)
}
pub fn encode_fixture_idle_invitation(
    invitation: &ProductionInvitation,
    policy: FixtureIdlePolicy,
) -> Result<Vec<u8>, InvalidIntent> {
    let config = fixture_idle_configuration(policy)?;
    let nested = encode_invitation(invitation)?;
    let mut bytes = b"HFTI\x03".to_vec();
    number(&mut bytes, config.len() as u64);
    bytes.extend(config);
    number(&mut bytes, nested.len() as u64);
    bytes.extend(nested);
    if bytes.len() > 16384 {
        return Err(InvalidIntent);
    }
    Ok(bytes)
}
pub fn decode_fixture_idle_invitation(
    bytes: &[u8],
    policy: FixtureIdlePolicy,
) -> Result<ProductionInvitation, InvalidIntent> {
    if bytes.len() > 16384 {
        return Err(InvalidIntent);
    }
    let config = fixture_idle_configuration(policy)?;
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(5)? != b"HFTI\x03" {
        return Err(InvalidIntent);
    }
    let n = usize::try_from(reader.number()?).map_err(|_| InvalidIntent)?;
    if reader.take(n)? != config {
        return Err(InvalidIntent);
    }
    let n = usize::try_from(reader.number()?).map_err(|_| InvalidIntent)?;
    let invitation = decode_invitation(reader.take(n)?)?;
    if reader.at != bytes.len() || encode_fixture_idle_invitation(&invitation, policy)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(invitation)
}
/// Caller must separately bind the canonical configuration digest using its digest port.
pub struct FixtureIdleLaunchValidator {
    pub policy: FixtureIdlePolicy,
    pub configuration_digest: hf_domain::ownership::Digest,
}
impl FixtureIdleLaunchValidator {
    fn invitation(&self, request: &PreparedRequest) -> Result<ProductionInvitation, InvalidIntent> {
        let invitation = decode_fixture_idle_invitation(&request.payload, self.policy)?;
        if invitation.configuration_digest != self.configuration_digest {
            return Err(InvalidIntent);
        }
        Ok(invitation)
    }
}
impl InitialIntentValidator for FixtureIdleLaunchValidator {
    fn backend(&self, _intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        Ok("claude")
    }

    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        let metadata = decode_metadata(&intent.metadata)?;
        if metadata.backend().name() != "claude" {
            return Err(InvalidIntent);
        }
        validate_initial(&self.invitation(request)?, request, intent, &metadata)
    }
}
impl SpawnProjectionValidator for FixtureIdleLaunchValidator {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        InitialIntentValidator::validate(self, &intent.preparation, &intent.create)?;
        validate_spawn(
            &decode_metadata(&intent.create.metadata)?,
            intent,
            facts,
            header,
            status,
            prompt,
        )
    }
}

impl RuntimeParticipantDecoder for FixtureIdleLaunchValidator {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        participants(&self.invitation(request)?, request)
    }
}
