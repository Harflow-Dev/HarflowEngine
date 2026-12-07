//! Production declaration admission and explicit isolated fixture policy.
use super::Error;
#[cfg(test)]
use hf_application::owner_runtime::DigestPort;
use hf_application::task_runtime::*;
use hf_domain::{ownership::PreparedRequest, task_runtime::*};
use hf_interfaces::task_runtime::*;
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Admission {
    #[default]
    Legacy,
    Declared(BackgroundRequirement),
    #[cfg(test)]
    Fixture(FixtureIdlePolicy),
}
impl Admission {
    #[cfg(test)]
    pub(super) fn for_invitation(invitation: &ProductionInvitation) -> Result<Self, Error> {
        for requirement in [
            BackgroundRequirement::Required,
            BackgroundRequirement::Incidental,
        ] {
            if invitation.configuration_digest == declaration_configuration_digest(requirement) {
                return Ok(Self::Declared(requirement));
            }
        }
        if invitation.configuration_digest == super::configuration_digest() {
            Ok(Self::Legacy)
        } else {
            Err(Error::Refused)
        }
    }
    pub(super) fn from_payload(bytes: &[u8]) -> Result<Self, Error> {
        let decoded = decode_production_invitation(bytes).map_err(|_| Error::Refused)?;
        Ok(decoded.requirement.map_or(Self::Legacy, Self::Declared))
    }
    pub(super) fn idle_policy(self) -> Option<FixtureIdlePolicy> {
        match self {
            Self::Declared(BackgroundRequirement::Incidental) => Some(FixtureIdlePolicy {
                requirement: hf_domain::owner_policy::Requirement::Incidental,
                idle_millis: INCIDENTAL_IDLE_MILLIS,
            }),
            #[cfg(test)]
            Self::Fixture(policy) => Some(policy),
            _ => None,
        }
    }
    pub(super) fn decode(self, bytes: &[u8]) -> Result<ProductionInvitation, Error> {
        #[cfg(test)]
        if let Self::Fixture(policy) = self {
            let invitation =
                decode_fixture_idle_invitation(bytes, policy).map_err(|_| Error::Refused)?;
            if invitation.configuration_digest != self.configuration()? {
                return Err(Error::Refused);
            }
            return Ok(invitation);
        }
        let decoded = decode_production_invitation(bytes).map_err(|_| Error::Refused)?;
        if matches!(self, Self::Declared(requirement) if decoded.requirement != Some(requirement)) {
            return Err(Error::Refused);
        }
        Ok(decoded.invitation)
    }
    pub(super) fn encode(self, invitation: &ProductionInvitation) -> Result<Vec<u8>, Error> {
        match self {
            Self::Legacy => encode_invitation(invitation),
            Self::Declared(requirement) => encode_declared_invitation(invitation, requirement),
            #[cfg(test)]
            Self::Fixture(policy) => encode_fixture_idle_invitation(invitation, policy),
        }
        .map_err(|_| Error::Refused)
    }
    pub(super) fn configuration(self) -> Result<hf_domain::ownership::Digest, Error> {
        match self {
            Self::Legacy => Ok(super::configuration_digest()),
            Self::Declared(requirement) => Ok(declaration_configuration_digest(requirement)),
            #[cfg(test)]
            Self::Fixture(policy) => Ok(hf_storage::Sha256Digest
                .digest_parts(&[&fixture_idle_configuration(policy).map_err(|_| Error::Refused)?])),
        }
    }
    #[cfg(test)]
    fn fixture(self) -> Result<FixtureIdleLaunchValidator, InvalidIntent> {
        let Self::Fixture(policy) = self else {
            return Err(InvalidIntent);
        };
        Ok(FixtureIdleLaunchValidator {
            policy,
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
        #[cfg(test)]
        if matches!(self, Self::Fixture(_)) {
            return InitialIntentValidator::validate(&self.fixture()?, request, intent);
        }
        InitialIntentValidator::validate(&CanonicalLaunchValidator, request, intent)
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
        #[cfg(test)]
        if matches!(self, Self::Fixture(_)) {
            return SpawnProjectionValidator::validate(
                &self.fixture()?,
                intent,
                facts,
                header,
                status,
                prompt,
            );
        }
        SpawnProjectionValidator::validate(
            &CanonicalLaunchValidator,
            intent,
            facts,
            header,
            status,
            prompt,
        )
    }
}
impl RuntimeParticipantDecoder for Admission {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        #[cfg(test)]
        if matches!(self, Self::Fixture(_)) {
            return self.fixture()?.participants(request);
        }
        CanonicalLaunchValidator.participants(request)
    }
}
#[cfg(test)]
pub(super) fn fixture_idle_configuration_digest(
    policy: FixtureIdlePolicy,
) -> Result<hf_domain::ownership::Digest, Error> {
    Admission::Fixture(policy).configuration()
}
