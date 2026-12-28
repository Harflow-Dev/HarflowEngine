use hf_application::task_lifecycle::{
    InitialProjectionFacts, InvalidInitialProjection, SessionProjectionValidator,
};
use hf_domain::task_runtime::LaunchIntent;

pub struct CanonicalSessionProjection;

impl SessionProjectionValidator for CanonicalSessionProjection {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &InitialProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
    ) -> Result<(), InvalidInitialProjection> {
        let metadata = super::decode_metadata(&intent.create.metadata)
            .map_err(|_| InvalidInitialProjection)?;
        if metadata.backend().chooses_session()
            || facts.backend != metadata.backend().name()
            || facts.task != &metadata.task
            || facts.session_id.is_none()
        {
            return Err(InvalidInitialProjection);
        }
        let (expected_header, expected_status) =
            super::spawn_projection_for(facts, metadata.launch.as_ref())
                .map_err(|_| InvalidInitialProjection)?;
        if header != expected_header || status != expected_status {
            return Err(InvalidInitialProjection);
        }
        Ok(())
    }
}
