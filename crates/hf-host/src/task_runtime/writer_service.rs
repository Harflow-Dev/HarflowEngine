//! Original writer service: command dispatch, spawn publication and capture.
use super::{Error, IntentReceiver, WriterEntry, io, stream::Stream, task_projection};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{ownership::PreparedRequest, task_runtime::*};
use hf_interfaces::task_runtime::*;
use hf_platform::task_runtime::raw::{PreparedRawCapture, RawCapture};
use hf_storage::TaskCreate;
pub(super) struct Runtime {
    pub(super) entry: WriterEntry,
    pub(super) intent: LaunchIntentCreate,
    pub(super) raw: Option<RawCapture>,
    prepared: Option<PreparedRawCapture>,
    pub(super) task: Option<TaskCreate>,
    pub(super) stream: Stream,
    pub(super) terminal: bool,
    pub(super) not_started: bool,
    pub(super) failure_tag: Option<&'static str>,
    pub(super) idle_permit: Option<(WriterEnvelope, IdleCandidate)>,
    pub(super) input_close_cause: Option<InputCloseCause>,
}
impl Runtime {
    pub(super) fn local_poisoned(&mut self) -> bool {
        !self.entry.writer().can_close_on_owner_loss()
            || self.raw.as_ref().is_some_and(RawCapture::is_poisoned)
            || self.entry.channel().is_poisoned()
    }
    /// Called only after receive_step reports empty-prefix EOF. Command success already
    /// establishes durable completion and a fully flushed acknowledgement, not receipt.
    pub(super) fn clean_owner_loss_boundary(&mut self) -> bool {
        let shape = matches!(
            (&self.raw, &self.prepared, &self.task),
            (Some(_), None, Some(_)) | (None, Some(_), None)
        );
        !self.terminal
            && !self.not_started
            && shape
            && !self.local_poisoned()
            && self.raw.as_ref().is_none_or(RawCapture::is_fully_published)
            && self.entry.channel().is_idle_healthy()
            && self.entry.hold().revalidate().is_ok()
    }
    /// The independent hold survives every descriptor close; no persistence or process
    /// operation is admitted here. Stderr is kept only for the best-effort final tag.
    pub(super) fn close_owner_lost(self) {
        let hold = self.entry.hold().clone();
        #[cfg(test)]
        let root = hold.root().to_owned();
        #[cfg(test)]
        super::seams::writer_teardown(super::seams::WriterTeardownStage::BeforeClose, &root);
        let Self {
            entry,
            intent,
            raw,
            prepared,
            task,
            stream,
            terminal: _,
            not_started: _,
            failure_tag: _,
            idle_permit: _,
            input_close_cause: _,
        } = self;
        drop(raw);
        drop(prepared);
        let error = entry.close();
        drop(intent);
        drop(task);
        drop(stream);
        #[cfg(test)]
        super::seams::writer_teardown(super::seams::WriterTeardownStage::DescriptorsClosed, &root);
        drop(hold);
        #[cfg(test)]
        super::seams::writer_teardown(super::seams::WriterTeardownStage::HoldDropped, &root);
        super::writer_cause::emit("owner_lost");
        drop(error);
    }
    pub(super) fn new(mut entry: WriterEntry) -> Result<Self, Box<(Error, WriterEntry)>> {
        let initialized = Self::initialize(&mut entry);
        // The first tag line wins: a prepare refusal has already named itself.
        let (intent, prepared, stream) = match initialized {
            Ok(value) => value,
            Err(error) => {
                super::writer_cause::emit("service");
                return Err(Box::new((error, entry)));
            }
        };
        let mut runtime = Self {
            entry,
            intent,
            raw: None,
            prepared: Some(prepared),
            task: None,
            stream,
            terminal: false,
            not_started: false,
            failure_tag: None,
            idle_permit: None,
            input_close_cause: None,
        };
        if let Err(error) = runtime.ack(WriterOutcome::Plain) {
            super::writer_cause::emit(runtime.failure_tag.unwrap_or("service"));
            return Err(Box::new((error, runtime.entry)));
        }
        Ok(runtime)
    }
    fn initialize(
        entry: &mut WriterEntry,
    ) -> Result<(LaunchIntentCreate, PreparedRawCapture, Stream), Error> {
        let v = entry.bootstrap().invitation.clone();
        let admission = entry.writer().admission;
        let payload = admission.encode(&v)?;
        let request = PreparedRequest {
            operation: v.binding.operation.clone(),
            session: v.ownership_session.clone(),
            reservation: v.reservation.clone(),
            attempt: v.binding.attempt.clone(),
            generation: v.binding.generation.clone(),
            digest: hf_storage::Sha256Digest.digest_parts(&[&payload]),
            payload,
        };
        let mut transfer = IntentReceiver::new_admitted(&request, admission)?;
        loop {
            let frame = io::receive(entry.channel(), io::deadline())?;
            if io::payload(&frame)? == b"HFTI-END\x01" {
                break;
            }
            transfer.push(&frame)?;
        }
        let intent = transfer.finish()?;
        let prepared = RawCapture::prepare(
            entry.hold().root(),
            Box::new(entry.hold().clone()),
            v.binding.clone(),
            io::deadline(),
        )
        .inspect_err(|_| super::writer_cause::emit("raw_capture_prepare"))?;
        let stream = if admission.0.is_some() {
            Stream::new_admitted(&v, true)?
        } else {
            Stream::new(&v)?
        };
        Ok((intent, prepared, stream))
    }
    pub(super) fn envelope(&mut self) -> Result<WriterEnvelope, Error> {
        let writer = self.entry.bootstrap().writer.clone();
        let e = self.entry.writer().evidence();
        Ok(WriterEnvelope {
            binding: e.binding.clone(),
            owner: e.ownership.owner.clone().ok_or(Error::Refused)?,
            writer,
            revision: e.revision,
            ownership_revision: e.ownership.revision,
        })
    }
    fn ack(&mut self, outcome: WriterOutcome) -> Result<(), Error> {
        let progress = self.raw.as_ref().map(RawCapture::progress);
        let source_binding = self
            .raw
            .as_ref()
            .map(|raw| super::binding::source_binding(raw, &self.entry.bootstrap().invitation));
        let ack = WriterAcknowledgement {
            outcome,
            envelope: self.envelope()?,
            stdout_end: progress.map_or(0, |p| p.stdout_end),
            stderr_end: progress.map_or(0, |p| p.stderr_end),
            close_input: self.stream.close_input(),
            terminal: self.terminal,
            source_binding,
        };
        let bytes = encode_writer_ack(&ack).map_err(|_| Error::Refused)?;
        self.send_ack(bytes)
    }
    pub(super) fn send_ack(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        #[cfg(test)]
        super::seams::writer_hit(super::seams::WriterPoint::BeforeAckSend, self).inspect_err(
            |_| {
                self.failure_tag = Some("ack_send");
            },
        )?;
        io::send(self.entry.channel(), io::frame(bytes), io::deadline()).inspect_err(|_| {
            self.failure_tag = Some("ack_send");
        })
    }
    pub(super) fn command(&mut self, command: WriterCommand) -> Result<(), Error> {
        #[cfg(test)]
        if let Some(delay) = super::seams::exchange_delay() {
            std::thread::sleep(delay);
        }
        if command.envelope != self.envelope()? || self.terminal {
            return Err(Error::Refused);
        }
        self.entry.hold().revalidate()?;
        #[cfg(test)]
        super::seams::writer_hit(super::seams::WriterPoint::BeforeParentCheck, self).inspect_err(
            |_| {
                self.failure_tag = Some("owner_lost_buffered");
            },
        )?;
        if hf_platform::process::current_parent_identity().as_ref()
            != Some(&command.envelope.owner.process)
        {
            self.failure_tag = Some("owner_lost_buffered");
            return Err(Error::Refused);
        }
        match command.operation {
            operation @ (WriterOperation::AbortStop { .. }
            | WriterOperation::RegisterStop { .. }
            | WriterOperation::ConfirmStop { .. }) => {
                let outcome = self.stop_command(operation)?;
                return self.ack(outcome);
            }
            operation @ (WriterOperation::CheckIdle { .. }
            | WriterOperation::ConfirmIdle(_)
            | WriterOperation::InputClosed { .. }) => return self.idle_command(operation),
            WriterOperation::SurvivorEvidence(bytes) => {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(75);
                let outcome = self.entry.writer().publish_survivors(&bytes, deadline)?;
                return self.ack(outcome);
            }
            WriterOperation::PollCancel => {
                if self.task.is_none() || self.raw.is_none() {
                    return Err(Error::Refused);
                }
                let outcome = self.entry.writer().poll_cancel(io::deadline())?;
                return self.ack(outcome);
            }
            WriterOperation::NotStarted { proof, reason } => {
                if self.task.is_some() || self.raw.is_some() {
                    return Err(Error::Refused);
                }
                let response = super::not_started::writer(&mut self.entry, proof, reason)?;
                let bytes = encode_not_started(&response).map_err(|_| Error::Refused)?;
                self.send_ack(bytes)?;
                self.not_started = true;
                return Ok(());
            }
            WriterOperation::Spawn { child, started_at } => self.spawn(child, &started_at)?,
            WriterOperation::Capture {
                stderr,
                offset,
                bytes,
            } => self.capture(stderr, offset, &bytes)?,
            WriterOperation::Finish { proof, finished_at } => self.finish(proof, &finished_at)?,
        }
        self.ack(WriterOutcome::Plain)
    }
    fn spawn(&mut self, child: hf_domain::process::ProcessIdentity, at: &str) -> Result<(), Error> {
        if self.task.is_some() {
            return Err(Error::Refused);
        }
        let metadata = decode_metadata(&self.intent.metadata).map_err(|_| Error::Refused)?;
        let task = task_projection::create(&metadata, self.intent.prompt.clone(), &child, at)?;
        self.entry
            .writer()
            .publish_spawn(&task, &child, io::deadline())?;
        self.raw = Some(self.prepared.take().ok_or(Error::Refused)?.bind(child));
        self.raw
            .as_mut()
            .ok_or(Error::Refused)?
            .view(io::deadline())?;
        self.task = Some(task);
        Ok(())
    }
    fn capture(&mut self, stderr: bool, offset: u64, bytes: &[u8]) -> Result<(), Error> {
        self.idle_permit = None;
        let raw = self.raw.as_mut().ok_or(Error::Refused)?;
        let progress = raw.progress();
        if offset
            != if stderr {
                progress.stderr_end
            } else {
                progress.stdout_end
            }
        {
            return Err(Error::Refused);
        }
        let view = raw.append(
            if stderr { &[] } else { bytes },
            if stderr { bytes } else { &[] },
            io::deadline(),
        )?;
        let mut observation = self.entry.writer().evidence().observation.clone();
        let progress = raw.progress();
        observation.stdout_end = progress.stdout_end;
        observation.stderr_end = progress.stderr_end;
        let events = if !stderr {
            self.stream.consume(bytes, &mut observation)?
        } else {
            Vec::new()
        };
        self.entry
            .writer()
            .publish_capture(&observation, &events, &view, io::deadline())?;
        raw.acknowledge(&view)?;
        Ok(())
    }
}
