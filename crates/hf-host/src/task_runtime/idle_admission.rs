//! Explicit fixture selection; defaults preserve the production v2 admission.
use super::Error;
use hf_application::{owner_runtime::DigestPort, task_runtime::*};
use hf_domain::{ownership::PreparedRequest, task_runtime::*};
use hf_interfaces::task_runtime::*;
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Admission(pub(super) Option<FixtureIdlePolicy>);
impl Admission {
    pub(super) fn decode(self, bytes: &[u8]) -> Result<ProductionInvitation, Error> {
        let invitation = match self.0 {
            None => decode_invitation(bytes),
            Some(policy) => decode_fixture_idle_invitation(bytes, policy),
        }
        .map_err(|_| Error::Refused)?;
        if self.0.is_some() && invitation.configuration_digest != self.configuration()? {
            return Err(Error::Refused);
        }
        Ok(invitation)
    }
    pub(super) fn encode(self, invitation: &ProductionInvitation) -> Result<Vec<u8>, Error> {
        match self.0 {
            None => encode_invitation(invitation),
            Some(policy) => encode_fixture_idle_invitation(invitation, policy),
        }
        .map_err(|_| Error::Refused)
    }
    pub(super) fn configuration(self) -> Result<hf_domain::ownership::Digest, Error> {
        match self.0 {
            None => Ok(super::configuration_digest()),
            Some(policy) => Ok(hf_storage::Sha256Digest
                .digest_parts(&[&fixture_idle_configuration(policy).map_err(|_| Error::Refused)?])),
        }
    }
    fn fixture(self) -> Result<FixtureIdleLaunchValidator, InvalidIntent> {
        Ok(FixtureIdleLaunchValidator {
            policy: self.0.ok_or(InvalidIntent)?,
            configuration_digest: self.configuration().map_err(|_| InvalidIntent)?,
        })
    }
}
impl InitialIntentValidator for Admission {
    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        match self.0 {
            None => InitialIntentValidator::validate(&CanonicalLaunchValidator, request, intent),
            Some(_) => InitialIntentValidator::validate(&self.fixture()?, request, intent),
        }
    }
}
impl SpawnProjectionValidator for Admission {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        match self.0 {
            None => SpawnProjectionValidator::validate(
                &CanonicalLaunchValidator,
                intent,
                facts,
                header,
                status,
                prompt,
            ),
            Some(_) => SpawnProjectionValidator::validate(
                &self.fixture()?,
                intent,
                facts,
                header,
                status,
                prompt,
            ),
        }
    }
}
impl RuntimeParticipantDecoder for Admission {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        match self.0 {
            None => CanonicalLaunchValidator.participants(request),
            Some(_) => self.fixture()?.participants(request),
        }
    }
}
/// Canonical configuration bytes are bound before T0, never selected from ambient state.
#[cfg(test)]
pub(super) fn fixture_idle_configuration_digest(
    policy: FixtureIdlePolicy,
) -> Result<hf_domain::ownership::Digest, Error> {
    Admission(Some(policy)).configuration()
}
