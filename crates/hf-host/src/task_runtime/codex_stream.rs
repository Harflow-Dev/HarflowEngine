use super::{Error, agent_stream::Diagnostic};
use hf_application::digest::DigestPort;
use hf_domain::{
    ownership::Id,
    stream_observation::{ResultClass, StreamAccumulator},
    task_launch::CliSessionId,
    task_lifecycle::{ExecutionObservation, ResultWitness},
    task_read::TaskId,
};
use hf_interfaces::{
    codex_ndjson::{CodexDrain, DrainedLine},
    task_runtime::{CapturedQuotaDiagnostic, codex_events},
};
use hf_storage::EventAppend;

pub(super) struct CodexStream {
    drain: CodexDrain,
    task: TaskId,
    attempt: Id,
    pub(super) next_seq: u64,
    pub(super) session: Option<CliSessionId>,
    pub(super) diagnostic: Option<Diagnostic>,
    result: Option<ResultWitness>,
    malformed: bool,
}

impl CodexStream {
    pub(super) fn new(task: TaskId, attempt: Id) -> Self {
        Self {
            drain: CodexDrain::default(),
            task,
            attempt,
            next_seq: 1,
            session: None,
            diagnostic: None,
            result: None,
            malformed: false,
        }
    }

    pub(super) fn consume(
        &mut self,
        mut bytes: &[u8],
        observation: &mut ExecutionObservation,
    ) -> Result<Vec<EventAppend>, Error> {
        let mut events = Vec::new();
        let mut full = false;
        let mut projected_bytes = 0;
        while !bytes.is_empty() && !self.malformed {
            let had_session = self.facts().session_id.is_some();
            let (consumed, line) = self.drain.feed(bytes);
            bytes = &bytes[consumed..];
            if let Some(mut line) = line {
                let mut next = observation.clone();
                let mut seq = self.next_seq;
                let session = self.stage_line(&mut line, had_session, &mut next)?;
                for event in codex_events(
                    &mut line,
                    session
                        .as_ref()
                        .map(|id| id.as_ref().map(CliSessionId::as_str)),
                    &self.task,
                    seq,
                    &super::timestamp()?,
                )
                .map_err(|_| Error::Refused)?
                {
                    super::event_retention::retain(
                        &mut seq,
                        &mut events,
                        &mut next,
                        event,
                        &mut full,
                        &mut projected_bytes,
                    )?;
                }
                self.commit_line(line, session.flatten(), &next);
                self.next_seq = seq;
                *observation = next;
            } else if self.drain.fault().is_some() {
                self.malformed = true;
                observation.observation_gap = true;
            }
        }
        Ok(events)
    }

    fn stage_line(
        &self,
        line: &mut DrainedLine,
        had_session: bool,
        next: &mut ExecutionObservation,
    ) -> Result<Option<Option<CliSessionId>>, Error> {
        if line.omitted != 0 {
            next.omitted_events = next
                .omitted_events
                .checked_add(line.omitted as u64)
                .ok_or(Error::Refused)?;
            next.observation_gap = true;
            next.event_projection_truncated = true;
        }
        if next.result.is_none()
            && self
                .facts()
                .terminal
                .as_ref()
                .is_some_and(|t| t.class == ResultClass::Success)
        {
            next.result = Some(ResultWitness {
                turn: self.attempt.clone(),
                digest: hf_storage::Sha256Digest.digest_parts(&[&line.bytes]),
                source_end: line.range.end,
                success: true,
            });
        }
        Ok(self
            .facts()
            .session_id
            .as_ref()
            .filter(|_| !had_session)
            .map(|id| CliSessionId::new(id.clone()).ok()))
    }

    fn commit_line(
        &mut self,
        line: DrainedLine,
        session: Option<CliSessionId>,
        next: &ExecutionObservation,
    ) {
        if session.is_some() {
            self.session = session;
        }
        if line.diagnostic
            && line.bytes.len() <= hf_interfaces::claude_ndjson::STRICT_WIRE_LINE_LIMIT
            && let Some(diagnostic) = self.facts().failure_diagnostic.clone()
        {
            self.diagnostic = Some((
                CapturedQuotaDiagnostic {
                    diagnostic,
                    start: line.range.start,
                    end: line.range.end,
                },
                hf_storage::Sha256Digest.digest_parts(&[&line.bytes]),
            ));
        }
        self.result.clone_from(&next.result);
    }

    pub(super) fn facts(&self) -> &StreamAccumulator {
        self.drain.facts()
    }

    pub(super) fn finish(&mut self) {
        self.malformed |= self.drain.pending_nonblank();
    }

    pub(super) fn malformed(&self) -> bool {
        self.malformed
    }

    pub(super) fn summary(&self) -> Option<(&str, &ResultWitness)> {
        if self.malformed {
            return None;
        }
        self.facts()
            .summary
            .as_deref()
            .filter(|s| s.len() <= 16_384)
            .zip(self.result.as_ref())
    }

    pub(super) fn status(
        &self,
        exit: hf_domain::process::ProcessExit,
        cancelled: bool,
        capture_loss: bool,
        stderr: Option<&hf_domain::stream_observation::FailureDiagnostic>,
    ) -> Result<&'static str, Error> {
        use hf_domain::{
            launch_options::LaunchBackend, process::ProcessExit,
            stream_observation::ExitObservation,
        };
        let mut facts = self.facts().clone();
        if let Some(stderr) = stderr {
            facts
                .failure_diagnostic
                .get_or_insert_with(|| stderr.clone());
        }
        let exit = match exit {
            ProcessExit::Code(code) => ExitObservation::Code(code),
            ProcessExit::Signal(signal) => ExitObservation::Signal(signal),
            ProcessExit::Unobserved => return Err(Error::Refused),
        };
        Ok(hf_application::backend_stream::settle_status(
            super::launch_backend::stream_policy(LaunchBackend::Codex),
            &facts,
            exit,
            cancelled,
            self.malformed || capture_loss,
        )
        .as_str())
    }
}
