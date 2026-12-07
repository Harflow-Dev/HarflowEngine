//! Private join of original-stream stop, inventory and current root-result evidence.
use super::{Error, idle_admission::Admission, stream::Stream};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    ownership::Id,
    task_lifecycle::{Completeness, ExecutionObservation, ObligationItem, ObligationWitness},
};
impl Stream {
    pub(super) fn incidental_observation(
        &self,
        admission: Admission,
        previous: &ExecutionObservation,
    ) -> Result<Option<ExecutionObservation>, Error> {
        if admission
            .idle_policy()
            .is_none_or(|p| p.requirement != hf_domain::owner_policy::Requirement::Incidental)
            || previous.exit != hf_domain::process::ProcessExit::Code(0)
            || previous.capture_known_loss
            || previous.observation_gap
            || self.malformed()
            || !previous.drained
            || !previous.input_closed
            || self
                .idle_candidate(previous.stdout_end, previous.stderr_end)
                .is_none()
        {
            return Ok(None);
        }
        let Some(stop) = self.stop.as_ref().filter(|s| s.qualified()) else {
            return Ok(None);
        };
        let Some((result, inventory)) =
            self.background.as_ref().and_then(|b| b.settled(&stop.task))
        else {
            return Ok(None);
        };
        if result.source_end != self.offset
            || result.source_end <= stop.stdout_end
            || result.turn != self.attempt
            || stop.envelope.binding.attempt != self.attempt
        {
            return Ok(None);
        }
        let Some(raw_digest) = &self.provenance else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        field(&mut bytes, b"incidental-settlement-v1");
        field(&mut bytes, admission.configuration()?.as_str().as_bytes());
        field(&mut bytes, self.attempt.as_str().as_bytes());
        field(&mut bytes, raw_digest.as_str().as_bytes());
        field(&mut bytes, stop.digest.as_str().as_bytes());
        field(&mut bytes, &stop.len.to_be_bytes());
        field(&mut bytes, &stop.stdout_end.to_be_bytes());
        field(&mut bytes, &stop.stderr_end.to_be_bytes());
        for value in [&stop.task, &stop.run, &stop.tool, &stop.request] {
            field(&mut bytes, value.as_bytes());
        }
        let mut items = Vec::new();
        for (task, failed) in inventory {
            let mut mapping = Vec::new();
            field(&mut mapping, b"incidental-item-v1");
            field(&mut mapping, self.attempt.as_str().as_bytes());
            field(&mut mapping, task.as_bytes());
            let digest = hf_storage::Sha256Digest.digest_parts(&[&mapping]);
            let id = Id::new(digest.as_str()[..32].to_owned()).map_err(|_| Error::Refused)?;
            field(&mut bytes, task.as_bytes());
            field(&mut bytes, id.as_str().as_bytes());
            field(&mut bytes, &[u8::from(failed)]);
            items.push(ObligationItem { id, failed });
        }
        let mut next = previous.clone();
        next.result = Some(result.clone());
        next.obligations = Completeness::Complete;
        next.obligation_witness = Some(ObligationWitness {
            turn: result.turn,
            record_digest: hf_storage::Sha256Digest.digest_parts(&[&bytes]),
            source_start: 0,
            source_end: self.offset,
            observed_items: items,
        });
        Ok(Some(next))
    }
}
fn field(bytes: &mut Vec<u8>, value: &[u8]) {
    bytes.extend_from_slice(&(value.len() as u64).to_be_bytes());
    bytes.extend_from_slice(value);
}

impl Stream {
    pub(super) fn natural_observation(
        &self,
        admission: Admission,
        previous: &ExecutionObservation,
    ) -> Result<Option<ExecutionObservation>, Error> {
        use hf_domain::task_runtime::BackgroundRequirement;
        if !matches!(
            admission,
            Admission::Declared(BackgroundRequirement::Incidental)
        ) || self.stop.is_some()
            || previous.exit != hf_domain::process::ProcessExit::Code(0)
            || previous.capture_known_loss
            || previous.observation_gap
            || self.malformed()
            || !previous.drained
            || !previous.input_closed
            || self
                .idle_candidate(previous.stdout_end, previous.stderr_end)
                .is_none()
        {
            return Ok(None);
        }
        let Some((result, inventory)) =
            self.background.as_ref().and_then(|b| b.naturally_settled())
        else {
            return Ok(None);
        };
        if result.source_end != self.offset || result.turn != self.attempt {
            return Ok(None);
        }
        let Some(raw_digest) = &self.provenance else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        field(&mut bytes, b"natural-settlement-v1");
        field(&mut bytes, admission.configuration()?.as_str().as_bytes());
        field(&mut bytes, self.attempt.as_str().as_bytes());
        field(&mut bytes, raw_digest.as_str().as_bytes());
        field(&mut bytes, result.digest.as_str().as_bytes());
        field(&mut bytes, &result.source_end.to_be_bytes());
        let mut items = Vec::new();
        for (task, _) in inventory {
            let mut mapping = Vec::new();
            field(&mut mapping, b"natural-item-v1");
            field(&mut mapping, self.attempt.as_str().as_bytes());
            field(&mut mapping, task.as_bytes());
            let digest = hf_storage::Sha256Digest.digest_parts(&[&mapping]);
            let id = Id::new(digest.as_str()[..32].to_owned()).map_err(|_| Error::Refused)?;
            field(&mut bytes, task.as_bytes());
            field(&mut bytes, id.as_str().as_bytes());
            items.push(ObligationItem { id, failed: false });
        }
        let mut next = previous.clone();
        next.result = Some(result.clone());
        next.obligations = Completeness::Complete;
        next.obligation_witness = Some(ObligationWitness {
            turn: result.turn,
            record_digest: hf_storage::Sha256Digest.digest_parts(&[&bytes]),
            source_start: 0,
            source_end: self.offset,
            observed_items: items,
        });
        Ok(Some(next))
    }
    pub(super) fn natural_summary(
        &self,
        result: &hf_domain::task_lifecycle::ResultWitness,
    ) -> Option<(&str, &hf_domain::task_lifecycle::ResultWitness)> {
        if self.malformed() || self.stop.is_some() {
            return None;
        }
        self.background.as_ref()?.natural_summary(result)
    }
}
