//! Private retained-source proof assembly for a detector-selected quota extent.
use hf_application::quota_capture::{QuotaCaptureFact, source_binding};
use hf_domain::{ownership::Digest, task_lifecycle::LifecycleBinding};
use hf_interfaces::task_runtime::CapturedQuotaDiagnostic;
use hf_platform::task_runtime::raw::{RawCapture, SyncedCaptureView, VerifiedQuotaCapture};
use std::{io, time::Instant};
pub(super) fn verify(
    raw: &mut RawCapture,
    view: &SyncedCaptureView,
    binding: &LifecycleBinding,
    diagnostic: &CapturedQuotaDiagnostic,
    digest: &Digest,
    deadline: Instant,
) -> io::Result<VerifiedQuotaCapture> {
    let (stdout_source, stderr_source) = raw.source_identities();
    let fact = QuotaCaptureFact {
        diagnostic: diagnostic.diagnostic.clone(),
        start: diagnostic.start,
        end: diagnostic.end,
        digest: digest.clone(),
        source_binding: source_binding(
            &hf_storage::Sha256Digest,
            binding,
            &stdout_source,
            &stderr_source,
        ),
        stdout_source,
        stderr_source,
    };
    raw.verify_quota_capture(view, &fact, &hf_storage::Sha256Digest, deadline)
}
