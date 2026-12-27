//! Line validation of the backend stream: boundaries, records and event retention.
use super::stream::{Fault, Stream};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    backend::{BackendRecord, RecordKind},
    task_lifecycle::{ExecutionObservation, ResultWitness},
};
use hf_interfaces::claude_ndjson::{Boundary, line_boundary};
type Events = Vec<hf_storage::EventAppend>;
impl Stream {
    /// Validates every record of one complete line, projects its events and only then
    /// commits the line's result facts.
    pub(super) fn line_records(
        &mut self,
        records: Vec<BackendRecord>,
        observation: &mut ExecutionObservation,
        events: &mut Events,
        retention_full: &mut bool,
    ) -> Result<(), Fault> {
        if self.suppress_repeat_init(&records)? {
            self.line.clear();
            return Ok(());
        }
        self.boundary()?;
        let root_metadata = self.background.is_none()
            && records.len() == 1
            && records[0].kind == RecordKind::Metadata
            && records[0].parent.is_none()
            && records[0].cli_session == self.session
            && records[0].attempt == self.attempt;
        let quota = root_metadata
            .then(|| hf_interfaces::claude_ndjson::root_rate_limit_diagnostic(&self.line))
            .flatten();
        let inert_metadata = self.terminal
            && self.initialized
            && root_metadata
            && hf_interfaces::claude_ndjson::root_inert_metadata(&self.line);
        for record in records {
            self.record(record, quota.is_some() || inert_metadata)?;
        }
        let at = super::timestamp()?;
        let mut projected_bytes = events.iter().map(|e| e.raw_len + 1).sum::<u64>();
        let start = self.offset - self.line.len() as u64;
        let projected = hf_interfaces::task_runtime::backend_events(
            &self.line,
            &self.task,
            self.next_seq,
            &at,
            start,
        )
        .map_err(|_| Fault::Malformed)?;
        for event in projected {
            self.retain(
                events,
                observation,
                event,
                retention_full,
                &mut projected_bytes,
            )?;
        }
        // Preserve the retained valid prefix while refusing guarded settlement after
        // observation loss. Bounded preview truncation alone is not evidence loss.
        if self.background.is_some() && observation.observation_gap {
            return Err(Fault::Malformed);
        }
        if self.pending_diagnostic.is_none() {
            self.pending_diagnostic =
                quota.map(
                    |diagnostic| hf_interfaces::task_runtime::CapturedQuotaDiagnostic {
                        diagnostic,
                        start,
                        end: self.offset,
                    },
                );
        }
        if self.pending_quota_digest.is_none() && self.pending_diagnostic.is_some() {
            self.pending_quota_digest = Some(hf_storage::Sha256Digest.digest_parts(&[&self.line]));
        }
        self.stage_turn_cap(start, observation);
        self.line.clear();
        self.commit(observation);
        Ok(())
    }
    fn stage_turn_cap(&mut self, start: u64, observation: &ExecutionObservation) {
        if self.background.is_none()
            && !observation.observation_gap
            && let Some(result) = self.staged.result.as_ref()
            && let Some(terminal) = hf_interfaces::task_runtime::root_turn_cap(&self.line)
        {
            self.staged.turn_cap = Some(hf_interfaces::task_runtime::CapturedTurnCap {
                terminal,
                result: result.clone(),
                start,
            });
        }
    }
    pub(super) fn quota_error(
        &mut self,
        diagnostic: hf_domain::stream_observation::FailureDiagnostic,
        session: Option<String>,
    ) -> Result<(), Fault> {
        if !self.initialized
            || self.background.is_some()
            || session.as_ref().is_some_and(|s| s != &self.session)
        {
            return Err(Fault::Malformed);
        }
        if self.pending_diagnostic.is_none() {
            self.pending_quota_digest = Some(hf_storage::Sha256Digest.digest_parts(&[&self.line]));
            self.pending_diagnostic = Some(hf_interfaces::task_runtime::CapturedQuotaDiagnostic {
                diagnostic,
                start: self.offset - self.line.len() as u64,
                end: self.offset,
            });
        }
        self.quota_error_seen = true;
        self.line.clear();
        Ok(())
    }
    fn suppress_repeat_init(&mut self, records: &[BackendRecord]) -> Result<bool, Fault> {
        if self.background.is_none()
            || !self.initialized
            || !records.iter().any(|r| r.kind == RecordKind::Init)
        {
            return Ok(false);
        }
        if records.len() != 1
            || records[0].parent.is_some()
            || records[0].cli_session != self.session
            || records[0].attempt != self.attempt
            || !self.tools.is_empty()
            || self.turn_open
            || !self.blocks.is_empty()
        {
            return Err(Fault::Malformed);
        }
        self.background
            .as_mut()
            .ok_or(Fault::Malformed)?
            .repeat_init()?;
        Ok(true)
    }
    fn retain(
        &mut self,
        events: &mut Events,
        observation: &mut ExecutionObservation,
        event: hf_interfaces::task_runtime::NormalizedEvent,
        retention_full: &mut bool,
        projected_bytes: &mut u64,
    ) -> Result<(), Fault> {
        observation.event_projection_truncated |= event.truncated;
        let bytes = event.body.len() as u64 + 1;
        if *retention_full
            || events.len() >= 64
            || observation
                .normalized_event_bytes
                .saturating_add(*projected_bytes)
                .saturating_add(bytes)
                > 64 * 1024 * 1024 - 131072
        {
            *retention_full = true;
            observation.omitted_events = observation
                .omitted_events
                .checked_add(1)
                .ok_or(super::Error::Refused)?;
            observation.observation_gap = true;
            observation.event_projection_truncated = true;
            return Ok(());
        }
        *projected_bytes += bytes;
        events.push(hf_storage::EventAppend {
            seq: self.next_seq,
            kind: event.kind,
            raw_len: event.body.len() as u64,
            body: event.body,
        });
        self.next_seq += 1;
        Ok(())
    }
    fn boundary(&mut self) -> Result<(), Fault> {
        let boundary = line_boundary(&self.line).map_err(|_| Fault::Malformed)?;
        if let Boundary::PermissionDenied(id) = &boundary {
            return if self.initialized
                && self.background.is_none()
                && !self.terminal
                && !self.staged.terminal
                && !self.turn_open
                && self.blocks.is_empty()
                && self
                    .tools
                    .iter()
                    .any(|(parent, tool)| parent.is_none() && tool == id)
            {
                Ok(())
            } else {
                Err(Fault::Malformed)
            };
        }
        if boundary == Boundary::SignedThinking {
            return if self.background.is_none() && self.turn_open && self.blocks.len() == 1 {
                Ok(())
            } else {
                Err(Fault::Malformed)
            };
        }
        if boundary != Boundary::None
            && let Some(background) = &mut self.background
        {
            background.activity();
        }
        match boundary {
            Boundary::Start if !self.turn_open && self.blocks.is_empty() => self.turn_open = true,
            Boundary::Stop if self.turn_open && self.blocks.is_empty() => self.turn_open = false,
            Boundary::BlockStart(index) if self.turn_open && !self.blocks.contains(&index) => {
                self.blocks.push(index)
            }
            Boundary::BlockStop(index) if self.turn_open => {
                let position = self
                    .blocks
                    .iter()
                    .position(|v| *v == index)
                    .ok_or(Fault::Malformed)?;
                self.blocks.remove(position);
            }
            Boundary::Delta(index) if self.turn_open && self.blocks.contains(&index) => (),
            Boundary::MessageDelta if self.turn_open => (),
            Boundary::None => (),
            _ => return Err(Fault::Malformed),
        }
        Ok(())
    }
    fn record(&mut self, r: BackendRecord, admitted_tail: bool) -> Result<(), Fault> {
        if r.cli_session != self.session
            || r.attempt != self.attempt
            || (self.terminal && self.background.is_none() && !admitted_tail)
            || self.staged.terminal
        {
            return Err(Fault::Malformed);
        }
        if !self.initialized {
            if r.kind != RecordKind::Init || r.parent.is_some() {
                return Err(Fault::Malformed);
            }
            self.initialized = true;
            self.staged.version = hf_interfaces::task_runtime::accepted_init_version(&self.line)
                .map_err(|_| Fault::Malformed)?;
        } else if r.kind == RecordKind::Init {
            return Err(Fault::Malformed);
        }
        if r.parent.is_none()
            && matches!(
                r.kind,
                RecordKind::Text(_) | RecordKind::ToolUse(_) | RecordKind::ToolResult { .. }
            )
            && let Some(background) = &mut self.background
        {
            background.activity();
        }
        match r.kind {
            RecordKind::ToolUse(id) => {
                let key = (r.parent, id);
                if self.seen.len() >= 128 || self.seen.contains(&key) {
                    return Err(Fault::Malformed);
                }
                self.seen.push(key.clone());
                self.tools.push(key);
            }
            RecordKind::ToolResult { id, is_error: _ } => {
                let key = (r.parent, id);
                let pos = self
                    .tools
                    .iter()
                    .position(|x| x == &key)
                    .ok_or(Fault::Malformed)?;
                self.tools.remove(pos);
            }
            RecordKind::Terminal { failed } if r.parent.is_none() => self.stage_result(failed)?,
            _ => (),
        }
        Ok(())
    }
    /// Stages the root result of the current line; it reaches the observation only when the
    /// whole line is valid.
    fn stage_result(&mut self, failed: bool) -> Result<(), Fault> {
        if let Some(background) = &self.background {
            background.admit_result()?;
        }
        if !self.tools.is_empty() || self.turn_open || !self.blocks.is_empty() {
            return Err(Fault::Malformed);
        }
        let digest = hf_storage::Sha256Digest.digest_parts(&[&self.line]);
        let witness = ResultWitness {
            turn: self.attempt.clone(),
            digest,
            source_end: self.offset,
            success: !failed,
        };
        if !failed
            && let Some(text) = hf_interfaces::task_runtime::successful_result_summary(&self.line)
                .map_err(|_| Fault::Malformed)?
        {
            self.staged.summary = Some((text, witness.clone()));
        }
        if !failed && self.background.is_none() {
            let report = hf_interfaces::task_runtime::ResultDenialReport::from_result_line(
                &self.line,
                self.version.as_deref(),
            )
            .map_err(|_| Fault::Malformed)?;
            if report.display_needed() {
                self.staged.denials = Some((report, witness.clone()));
            }
        }
        self.staged.terminal = true;
        self.staged.result = Some(witness);
        Ok(())
    }
}
