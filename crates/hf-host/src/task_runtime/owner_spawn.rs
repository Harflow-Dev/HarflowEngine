//! Agent spawn, capture-reader start, T2 publication and the Started reply.
use super::owner_retain::StartupStep;
use super::{Error, io, owner_runtime::Runtime};
use hf_domain::{ownership::Fence, process::ProcessIdentity, task_launch::*, task_runtime::*};
use hf_interfaces::task_runtime::*;
use hf_platform::process::{
    CaptureOrigin, MacIdentity, ReaderPolicy, RetainedOwnedChild, SpawnSpec, StdinSource,
};
use std::{ffi::OsString, time::Duration};
impl Runtime {
    pub(super) fn spawn_agent(
        &mut self,
        prepared: PreparedInvocation,
        environment: Vec<(OsString, OsString)>,
    ) -> Result<(), Error> {
        let input = prepared.initial_input;
        let stdin = prepared.stdin;
        let spec = SpawnSpec {
            executable: prepared.executable.binary.physical_path.into(),
            cwd: prepared.cwd.into(),
            args: prepared.args.into_iter().map(OsString::from).collect(),
            environment,
            capture_limit: 0,
        };
        self.startup_step = Some(StartupStep::ChildSpawn);
        let child = self.spawn_and_capture(spec, stdin)?;
        self.startup_step = Some(StartupStep::SpawnPublication);
        let envelope = self.publish_spawn(&child)?;
        #[cfg(test)]
        super::seams::owner_hit(super::seams::OwnerPoint::AfterT2, self)?;
        self.startup_step = Some(StartupStep::InitialInput);
        self.write_initial_input(&input, stdin)?;
        #[cfg(test)]
        super::seams::owner_hit(super::seams::OwnerPoint::BeforeStarted, self)?;
        self.startup_step = Some(StartupStep::StartedReply);
        self.send_started(envelope, child)
    }
    fn spawn_and_capture(
        &mut self,
        spec: SpawnSpec,
        stdin: PreparedStdin,
    ) -> Result<ProcessIdentity, Error> {
        let source = match stdin {
            PreparedStdin::Null => StdinSource::Null,
            PreparedStdin::LivePipe | PreparedStdin::PipeOnce => StdinSource::Pipe,
        };
        self.agent = Some(RetainedOwnedChild::spawn_in_owner_group_with_stdin(
            spec,
            source,
            &MacIdentity,
            self.startup,
        )?);
        let child = self
            .agent
            .as_ref()
            .and_then(RetainedOwnedChild::registered_identity)
            .cloned()
            .ok_or(Error::Refused)?;
        let envelope = self.envelope.as_ref().ok_or(Error::Refused)?.clone();
        // Anticipated tag grants drainage only; exact T2 acknowledgement is required
        // before these bytes may be published or a Started response constructed.
        let origin = CaptureOrigin {
            child: child.clone(),
            fence: Fence {
                operation: envelope.binding.operation.clone(),
                generation: envelope.binding.generation.clone(),
                attempt: envelope.binding.attempt.clone(),
                owner: envelope.owner.clone(),
                revision: envelope.ownership_revision + 1,
            },
        };
        self.origin = Some(origin.clone());
        let policy = ReaderPolicy::production();
        #[cfg(test)]
        let policy = super::seams::reader_policy(policy);
        self.reader = Some(
            self.agent
                .as_mut()
                .ok_or(Error::Refused)?
                .start_capture_reader(origin, policy)?,
        );
        Ok(child)
    }
    fn publish_spawn(&mut self, child: &ProcessIdentity) -> Result<WriterEnvelope, Error> {
        self.exchange_by(
            WriterOperation::Spawn {
                child: child.clone(),
                started_at: super::timestamp()?,
            },
            self.startup,
        )?;
        let envelope = self.envelope.as_ref().ok_or(Error::Refused)?.clone();
        if self
            .origin
            .as_ref()
            .is_none_or(|origin| origin.fence.revision != envelope.ownership_revision)
        {
            return Err(Error::Refused);
        }
        Ok(envelope)
    }
    fn send_started(
        &mut self,
        envelope: WriterEnvelope,
        child: ProcessIdentity,
    ) -> Result<(), Error> {
        let bytes = encode_started(&Started {
            envelope,
            child,
            source_binding: self.source_binding.clone().ok_or(Error::Refused)?,
        })
        .map_err(|_| Error::Refused)?;
        io::send(self.entry.channel(), io::frame(bytes), self.startup)?;
        Ok(())
    }
    /// Delivers the initial input of the shape. Live keeps its pipe for owner-controlled EOF;
    /// the one-shot shapes close their input here (`PipeOnce` after the bytes, `Null` never had a
    /// pipe), so their input is closed from the start. The checks after delivery run for every
    /// shape: writer liveness, capture health and hold revalidation.
    fn write_initial_input(&mut self, input: &[u8], stdin: PreparedStdin) -> Result<(), Error> {
        match stdin {
            PreparedStdin::LivePipe => self.write_live(input)?,
            PreparedStdin::PipeOnce => self.write_once(input)?,
            PreparedStdin::Null => self.input_closed = true,
        }
        let progress = self
            .reader
            .as_ref()
            .ok_or(Error::Refused)?
            .view()
            .snapshot();
        if (progress.discard && !progress.overflowed)
            || progress.stdout.error.is_some()
            || progress.stderr.error.is_some()
            || self.writer.as_mut().ok_or(Error::Refused)?.try_wait()?
                != hf_domain::process::ProcessExit::Unobserved
        {
            return Err(Error::Refused);
        }
        self.entry.hold().revalidate()?;
        Ok(())
    }
    fn write_live(&mut self, input: &[u8]) -> Result<(), Error> {
        let deadline = self.startup;
        while self.input_bytes < input.len() as u64 {
            let count = self
                .agent
                .as_mut()
                .ok_or(Error::Refused)?
                .write_stdin(&input[self.input_bytes as usize..], deadline)?;
            self.input_bytes += count as u64;
            if std::time::Instant::now() >= deadline {
                return Err(Error::Poisoned);
            }
            if count == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }
    /// Python tasks.py:2638-2643, 4955-4991. A reader that is already gone ends the write and is
    /// not a launch failure; the input is closed after every attempt. `input_bytes` counts what
    /// the pipe accepted, not what the child consumed. The deadline poisons (bounded time).
    fn write_once(&mut self, input: &[u8]) -> Result<(), Error> {
        let deadline = self.startup;
        let result = self.drain_once(input, deadline);
        self.agent.as_mut().ok_or(Error::Refused)?.close_stdin();
        self.input_closed = true;
        result
    }
    fn drain_once(&mut self, input: &[u8], deadline: std::time::Instant) -> Result<(), Error> {
        while self.input_bytes < input.len() as u64 {
            let written = self
                .agent
                .as_mut()
                .ok_or(Error::Refused)?
                .write_stdin(&input[self.input_bytes as usize..], deadline);
            let count = match written {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            self.input_bytes += count as u64;
            if std::time::Instant::now() >= deadline {
                return Err(Error::Poisoned);
            }
            if count == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }
}
