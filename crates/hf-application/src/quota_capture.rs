//! Private bounded quota facts and retained-source admission ports.
use crate::{
    digest::DigestPort,
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureRequest},
};
use hf_domain::{
    capture::FileIdentity,
    ownership::Digest,
    stream_observation::{DiagnosticSource, FailureDiagnostic, ResetAt},
    task_lifecycle::LifecycleBinding,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaCaptureFact {
    pub diagnostic: FailureDiagnostic,
    pub start: u64,
    pub end: u64,
    pub digest: Digest,
    pub stdout_source: FileIdentity,
    pub stderr_source: FileIdentity,
    pub source_binding: Digest,
}
impl QuotaCaptureFact {
    pub fn stderr(&self) -> bool {
        self.diagnostic.source == DiagnosticSource::Stderr
    }
    pub fn valid(&self) -> bool {
        let d = &self.diagnostic;
        let source = matches!(
            d.source,
            DiagnosticSource::Stderr
                | DiagnosticSource::Stream(
                    "stream:rate_limit_event" | "stream:error" | "stream:turn.failed"
                )
        );
        let reset = match &d.reset_at {
            None => true,
            Some(ResetAt::Text(s)) => hf_domain::usage_limit::valid_reset_text(s),
            Some(ResetAt::Number(s)) => valid_number(&s.0),
        };
        source
            && reset
            && (!self.stderr() || d.reset_at.is_none())
            && d.category == "usage_limit"
            && d.reason == hf_domain::usage_limit::USAGE_LIMIT_REASON
            && self.start < self.end
            && self.end <= 64 * 1024 * 1024
            && self.end - self.start
                <= if self.stderr() {
                    64 * 1024 + 1
                } else {
                    1024 * 1024 + 1
                }
            && self.stdout_source.inode != 0
            && self.stderr_source.inode != 0
    }
}
fn valid_number(s: &str) -> bool {
    if s.is_empty() || s.len() > 128 || s.trim() != s || s.starts_with('+') {
        return false;
    }
    let mantissa = s.split(['e', 'E']).next().unwrap_or("");
    let unsigned = mantissa.strip_prefix('-').unwrap_or(mantissa);
    if unsigned.is_empty()
        || unsigned.starts_with('.')
        || unsigned.ends_with('.')
        || (unsigned.starts_with('0') && unsigned.len() > 1 && !unsigned.starts_with("0."))
    {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
        && s.parse::<f64>().is_ok_and(f64::is_finite)
}
pub struct QuotaCaptureRequest<'a> {
    pub capture: DurableCaptureRequest<'a>,
    pub fact: &'a QuotaCaptureFact,
}
pub trait QuotaCaptureAdmission {
    fn fact(&self) -> &QuotaCaptureFact;
    fn admit(&self, request: &QuotaCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused>;
}
/// Existing acceptance/acknowledgement binding; byte assembly is shared unchanged.
pub fn source_binding(
    digest: &dyn DigestPort,
    binding: &LifecycleBinding,
    out: &FileIdentity,
    err: &FileIdentity,
) -> Digest {
    digest.digest_parts(&[
        binding.task.as_str().as_bytes(),
        binding.operation.as_str().as_bytes(),
        binding.attempt.as_str().as_bytes(),
        binding.generation.as_str().as_bytes(),
        &out.device.to_be_bytes(),
        &out.inode.to_be_bytes(),
        &err.device.to_be_bytes(),
        &err.inode.to_be_bytes(),
    ])
}
