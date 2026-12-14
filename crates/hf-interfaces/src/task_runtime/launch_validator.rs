//! The canonical launch validators: they decode the declared invitation with its configuration
//! digest checked, then apply the legacy checks to the normalized payload. The digest is checked
//! on every decode, with the port when there is one (`LaunchValidator`) and against the pinned
//! constants of the legacy shape otherwise (`CanonicalLaunchValidator`, which refuses every
//! other shape).
use super::metadata::{LegacyLaunchValidator, decode_metadata};
use hf_application::{owner_runtime::DigestPort, task_runtime::*};
use hf_domain::{ownership::PreparedRequest, task_runtime::*};

/// Legacy-shape-only validator: it has no digest port, so it refuses every declared (v2)
/// configuration. Production uses `LaunchValidator`; this one serves legacy payloads and tests.
pub struct CanonicalLaunchValidator;
#[derive(Clone, Copy)]
struct Checked<'a>(Option<&'a dyn DigestPort>);
/// The canonical validator of production launches: it can verify every declared shape.
pub struct LaunchValidator<'a> {
    pub digest: &'a dyn DigestPort,
}
impl Checked<'_> {
    fn decode(self, bytes: &[u8]) -> Result<super::DecodedInvitation, InvalidIntent> {
        super::declaration::decode_checked(self.0, bytes)
    }
    fn initial(
        self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        let decoded = self.decode(&request.payload)?;
        // The metadata states exactly the launch the declaration binds.
        let m = decode_metadata(&intent.metadata)?;
        let declared_launch = (!decoded.launch.is_legacy()
            || !decoded.shape.is_live()
            || decoded.prompt_policy.extension().is_some())
        .then(|| (decoded.launch.clone(), decoded.shape, decoded.prompt_policy));
        if m.launch
            .as_ref()
            .map(|l| (l.options.clone(), l.shape, l.prompt_policy))
            != declared_launch
        {
            return Err(InvalidIntent);
        }
        let mut normalized = request.clone();
        normalized.payload = super::encode_invitation(&decoded.invitation)?;
        InitialIntentValidator::validate(&LegacyLaunchValidator, &normalized, intent)
    }
    fn spawn(
        self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        self.initial(&intent.preparation, &intent.create)?;
        let mut normalized = intent.clone();
        normalized.preparation.payload =
            super::encode_invitation(&self.decode(&intent.preparation.payload)?.invitation)?;
        SpawnProjectionValidator::validate(
            &LegacyLaunchValidator,
            &normalized,
            facts,
            header,
            status,
            prompt,
        )
    }
    fn participants(
        self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        let mut normalized = request.clone();
        normalized.payload = super::encode_invitation(&self.decode(&request.payload)?.invitation)?;
        LegacyLaunchValidator.participants(&normalized)
    }
}
impl InitialIntentValidator for CanonicalLaunchValidator {
    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        Checked(None).initial(request, intent)
    }
}
impl SpawnProjectionValidator for CanonicalLaunchValidator {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        Checked(None).spawn(intent, facts, header, status, prompt)
    }
}
impl RuntimeParticipantDecoder for CanonicalLaunchValidator {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        Checked(None).participants(request)
    }
}
impl InitialIntentValidator for LaunchValidator<'_> {
    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        Checked(Some(self.digest)).initial(request, intent)
    }
}
impl SpawnProjectionValidator for LaunchValidator<'_> {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        Checked(Some(self.digest)).spawn(intent, facts, header, status, prompt)
    }
}
impl RuntimeParticipantDecoder for LaunchValidator<'_> {
    fn participants(
        &self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        Checked(Some(self.digest)).participants(request)
    }
}
