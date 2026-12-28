//! Bounded diagnostics from positively published and acknowledged stderr bytes.
use hf_domain::usage_limit::claude_stderr_diagnostic;
use hf_interfaces::task_runtime::{CapturedQuotaDiagnostic, STDERR_LINE_LIMIT};

#[derive(Clone)]
pub(super) struct StderrScanner {
    detector: fn(&str) -> Option<hf_domain::stream_observation::FailureDiagnostic>,
    line: Vec<u8>,
    offset: u64,
    start: u64,
    discard: bool,
    invalid: bool,
    diagnostic: Option<CapturedQuotaDiagnostic>,
    digest: Option<hf_domain::ownership::Digest>,
}
impl Default for StderrScanner {
    fn default() -> Self {
        Self {
            detector: claude_stderr_diagnostic,
            line: Vec::new(),
            offset: 0,
            start: 0,
            discard: false,
            invalid: false,
            diagnostic: None,
            digest: None,
        }
    }
}
impl StderrScanner {
    pub(super) fn for_backend(backend: hf_domain::launch_options::LaunchBackend) -> Self {
        if backend.chooses_session() {
            Self::default()
        } else {
            Self {
                detector: hf_domain::usage_limit::coded_stderr_diagnostic,
                ..Self::default()
            }
        }
    }

    pub(super) fn feed(&mut self, offset: u64, bytes: &[u8]) {
        if offset != self.offset {
            self.invalid = true;
            self.line.clear();
        }
        for &byte in bytes {
            self.offset = self.offset.saturating_add(1);
            if byte == b'\n' {
                self.inspect(true);
                self.line.clear();
                self.discard = false;
                self.start = self.offset;
            } else if !self.discard && !self.invalid && self.diagnostic.is_none() {
                if self.line.len() == STDERR_LINE_LIMIT {
                    self.line.clear();
                    self.discard = true;
                } else {
                    self.line.push(byte);
                }
            }
        }
    }
    fn inspect(&mut self, terminated: bool) {
        if self.invalid || self.discard || self.diagnostic.is_some() || self.line.is_empty() {
            return;
        }
        if let Some(diagnostic) = (self.detector)(&String::from_utf8_lossy(&self.line)) {
            use hf_application::digest::DigestPort;
            self.digest =
                terminated.then(|| hf_storage::Sha256Digest.digest_parts(&[&self.line, b"\n"]));
            self.diagnostic = Some(CapturedQuotaDiagnostic {
                diagnostic,
                start: self.start,
                end: self.offset,
            });
        }
    }
    /// Caller supplies only an exactly matched, clean, drained final endpoint.
    pub(super) fn finish(&mut self, end: u64) {
        if end == self.offset {
            self.inspect(false);
        } else {
            self.invalid = true;
        }
    }
    pub(super) fn digest(&self) -> Option<&hf_domain::ownership::Digest> {
        self.digest.as_ref()
    }
    pub(super) fn diagnostic(&self) -> Option<&CapturedQuotaDiagnostic> {
        (!self.invalid)
            .then_some(self.diagnostic.as_ref())
            .flatten()
    }
}
