//! The canonical launch validators: they decode the declared invitation with its configuration
//! digest checked, then check the decoded fields against the bound request and metadata. The digest is checked
//! on every decode, with the port when there is one (`LaunchValidator`) and against the pinned
//! constants of the legacy shape otherwise (`CanonicalLaunchValidator`, which refuses every
//! other shape).
use super::metadata::{
    InitialLaunchMetadata, decode_metadata, participants, validate_initial, validate_spawn,
};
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
    ) -> Result<InitialLaunchMetadata, InvalidIntent> {
        let decoded = self.decode(&request.payload)?;
        let m = decode_metadata(&intent.metadata)?;
        let declared_launch = decoded.declared().filter(|launch| !launch.is_legacy());
        if m.backend() != decoded.backend
            || m.launch.as_ref().map(|l| (&l.options, l.shape))
                != declared_launch.as_ref().map(|l| (&l.launch, l.shape))
        {
            return Err(InvalidIntent);
        }
        validate_initial(&decoded.invitation, request, intent, &m)?;
        Ok(m)
    }

    fn spawn(
        self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        let metadata = self.initial(&intent.preparation, &intent.create)?;
        validate_spawn(&metadata, intent, facts, header, status, prompt)
    }

    fn participants(
        self,
        request: &PreparedRequest,
    ) -> Result<Vec<hf_domain::process::ProcessIdentity>, InvalidIntent> {
        participants(&self.decode(&request.payload)?.invitation, request)
    }
}
impl InitialIntentValidator for CanonicalLaunchValidator {
    fn backend(&self, intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        Ok(decode_metadata(&intent.metadata)?.backend().name())
    }

    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        Checked(None).initial(request, intent).map(|_| ())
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
    fn backend(&self, intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        CanonicalLaunchValidator.backend(intent)
    }

    fn validate(
        &self,
        request: &PreparedRequest,
        intent: &LaunchIntentCreate,
    ) -> Result<(), InvalidIntent> {
        Checked(Some(self.digest))
            .initial(request, intent)
            .map(|_| ())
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
