//! Immutable quota extent proof from the original retained raw descriptors.
use super::{RawCapture, SyncedCaptureView, refused, timely};
use hf_application::{
    digest::DigestPort,
    quota_capture::{QuotaCaptureAdmission, QuotaCaptureFact, QuotaCaptureRequest, source_binding},
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureAdmission},
};
use std::{io, time::Instant};

pub struct VerifiedQuotaCapture {
    view: SyncedCaptureView,
    fact: QuotaCaptureFact,
}
impl QuotaCaptureAdmission for VerifiedQuotaCapture {
    fn fact(&self) -> &QuotaCaptureFact {
        &self.fact
    }
    fn admit(&self, request: &QuotaCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        if request.fact != &self.fact {
            return Err(CaptureAdmissionRefused);
        }
        self.view.admit(&request.capture)
    }
}
impl RawCapture {
    pub fn verify_quota_capture(
        &mut self,
        view: &SyncedCaptureView,
        fact: &QuotaCaptureFact,
        digest: &dyn DigestPort,
        deadline: Instant,
    ) -> io::Result<VerifiedQuotaCapture> {
        if self.poisoned {
            return Err(refused());
        }
        self.poisoned = true;
        self.validate(deadline)?;
        let (out, err) = self.source_identities();
        let (previous, next) = if fact.stderr() {
            (self.published.stderr_end, self.synced.stderr_end)
        } else {
            (self.published.stdout_end, self.synced.stdout_end)
        };
        if !fact.valid()
            || view.binding != self.binding
            || view.child != self.child
            || view.previous != self.published
            || view.next != self.synced
            || view._sources != (out.clone(), err.clone())
            || fact.stdout_source != out
            || fact.stderr_source != err
            || fact.source_binding != source_binding(digest, &self.binding, &out, &err)
            || fact.end <= previous
            || fact.end > next
        {
            return Err(refused());
        }
        let file = if fact.stderr() {
            &self.stderr
        } else {
            &self.stdout
        };
        let bytes = file.read_range(fact.start, (fact.end - fact.start) as usize)?;
        if bytes.last() != Some(&b'\n') || digest.digest_parts(&[&bytes]) != fact.digest {
            return Err(refused());
        }
        self.validate(deadline)?;
        timely(deadline)?;
        self.poisoned = false;
        Ok(VerifiedQuotaCapture {
            view: SyncedCaptureView {
                binding: view.binding.clone(),
                child: view.child.clone(),
                previous: view.previous,
                next: view.next,
                _sources: view._sources.clone(),
            },
            fact: fact.clone(),
        })
    }
}
