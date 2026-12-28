//! Production declaration admission and explicit isolated fixture policy.
use super::Error;
#[cfg(test)]
use hf_application::owner_runtime::DigestPort;
use hf_application::task_runtime::*;
use hf_domain::{
    launch_options::{ClaudePromptPolicy, LaunchBackend, LaunchOptions, StdinShape},
    ownership::PreparedRequest,
    task_runtime::*,
};
use hf_interfaces::task_runtime::*;
#[derive(Clone, Debug, Default)]
pub(super) enum Admission {
    #[default]
    Legacy,
    /// The caller's declaration: background requirement, launch options and stdin shape.
    Declared(DeclaredLaunch),
    #[cfg(test)]
    Fixture(FixtureIdlePolicy),
}
impl Admission {
    /// The declaration of a run that asked for nothing beyond the first checkpoint's shape.
    #[cfg(test)]
    pub(super) fn declared(requirement: BackgroundRequirement) -> Self {
        Self::Declared(DeclaredLaunch::legacy(requirement))
    }
    pub(super) fn requirement(&self) -> Option<BackgroundRequirement> {
        match self {
            Self::Declared(declared) => Some(declared.requirement),
            _ => None,
        }
    }
    pub(super) fn incidental(&self) -> bool {
        self.requirement() == Some(BackgroundRequirement::Incidental)
    }
    /// The launch options and stdin shape this admission binds; legacy and fixtures are the
    /// first checkpoint's unrestricted live shape.
    pub(super) fn backend(&self) -> LaunchBackend {
        match self {
            Self::Declared(declared) => declared.backend,
            _ => LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
        }
    }
    pub(super) fn launch(&self) -> (LaunchOptions, StdinShape) {
        match self {
            Self::Declared(declared) => (declared.launch.clone(), declared.shape),
            _ => (LaunchOptions::legacy(), StdinShape::Live),
        }
    }
    #[cfg(test)]
    pub(super) fn for_invitation(invitation: &ProductionInvitation) -> Result<Self, Error> {
        for requirement in [
            BackgroundRequirement::Required,
            BackgroundRequirement::Incidental,
        ] {
            if invitation.configuration_digest == declaration_configuration_digest(requirement) {
                return Ok(Self::declared(requirement));
            }
        }
        if invitation.configuration_digest == super::configuration_digest() {
            Ok(Self::Legacy)
        } else {
            Err(Error::Refused)
        }
    }
    /// The declaration a payload carries. A declared configuration digest is the SHA-256 of its
    /// configuration bytes; the codec cannot hash, so each process entry checks it here.
    pub(super) fn from_payload(bytes: &[u8]) -> Result<Self, Error> {
        let decoded = decode_production_invitation_with(&hf_storage::Sha256Digest, bytes)
            .map_err(|_| Error::Refused)?;
        let Some(declared) = decoded.declared() else {
            return Ok(Self::Legacy);
        };
        let admission = Self::Declared(declared);
        if decoded.invitation.configuration_digest != admission.configuration()? {
            return Err(Error::Refused);
        }
        Ok(admission)
    }
    pub(super) fn idle_policy(&self) -> Option<FixtureIdlePolicy> {
        match self {
            Self::Declared(declared)
                if declared.requirement == BackgroundRequirement::Incidental =>
            {
                Some(FixtureIdlePolicy {
                    requirement: hf_domain::owner_policy::Requirement::Incidental,
                    idle_millis: INCIDENTAL_IDLE_MILLIS,
                })
            }
            #[cfg(test)]
            Self::Fixture(policy) => Some(*policy),
            _ => None,
        }
    }
    pub(super) fn decode(&self, bytes: &[u8]) -> Result<ProductionInvitation, Error> {
        #[cfg(test)]
        if let Self::Fixture(policy) = *self {
            let invitation =
                decode_fixture_idle_invitation(bytes, policy).map_err(|_| Error::Refused)?;
            if invitation.configuration_digest != self.configuration()? {
                return Err(Error::Refused);
            }
            return Ok(invitation);
        }
        let decoded = decode_production_invitation_with(&hf_storage::Sha256Digest, bytes)
            .map_err(|_| Error::Refused)?;
        if matches!(self, Self::Declared(declared) if decoded.declared().as_ref() != Some(declared))
        {
            return Err(Error::Refused);
        }
        Ok(decoded.invitation)
    }
    pub(super) fn encode(&self, invitation: &ProductionInvitation) -> Result<Vec<u8>, Error> {
        match self {
            Self::Legacy => encode_invitation(invitation),
            Self::Declared(declared) => {
                encode_declared_launch(&hf_storage::Sha256Digest, invitation, declared)
            }
            #[cfg(test)]
            Self::Fixture(policy) => encode_fixture_idle_invitation(invitation, *policy),
        }
        .map_err(|_| Error::Refused)
    }
    pub(super) fn configuration(&self) -> Result<hf_domain::ownership::Digest, Error> {
        match self {
            Self::Legacy => Ok(super::configuration_digest()),
            Self::Declared(declared) => configuration_digest(&hf_storage::Sha256Digest, declared)
                .map_err(|_| Error::Refused),
            #[cfg(test)]
            Self::Fixture(policy) => Ok(hf_storage::Sha256Digest.digest_parts(&[
                &fixture_idle_configuration(*policy).map_err(|_| Error::Refused)?,
            ])),
        }
    }
    #[cfg(test)]
    fn fixture(&self) -> Result<FixtureIdleLaunchValidator, InvalidIntent> {
        let Self::Fixture(policy) = self else {
            return Err(InvalidIntent);
        };
        Ok(FixtureIdleLaunchValidator {
            policy: *policy,
            configuration_digest: self.configuration().map_err(|_| InvalidIntent)?,
        })
    }
}
impl InitialIntentValidator for Admission {
    fn backend(&self, intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        LaunchValidator {
            digest: &hf_storage::Sha256Digest,
        }
        .backend(intent)
    }

    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        #[cfg(test)]
        if matches!(self, Self::Fixture(_)) {
            return InitialIntentValidator::validate(&self.fixture()?, request, intent);
        }
        InitialIntentValidator::validate(
            &LaunchValidator {
                digest: &hf_storage::Sha256Digest,
            },
            request,
            intent,
        )
    }
}
impl SpawnProjectionValidator for Admission {
    fn initial_user_message(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
    ) -> Result<Option<InitialUserMessage>, InvalidIntent> {
        if self.idle_policy().is_some() || self.launch().1 != StdinShape::Live {
            return Ok(None);
        }
        initial_user_message(
            &intent.binding.task,
            &intent.create.prompt,
            facts.initial.started_at,
        )
        .map(Some)
    }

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
            &LaunchValidator {
                digest: &hf_storage::Sha256Digest,
            },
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
        LaunchValidator {
            digest: &hf_storage::Sha256Digest,
        }
        .participants(request)
    }
}
#[cfg(test)]
pub(super) fn fixture_idle_configuration_digest(
    policy: FixtureIdlePolicy,
) -> Result<hf_domain::ownership::Digest, Error> {
    Admission::Fixture(policy).configuration()
}
