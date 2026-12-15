//! Storage-free original-owner observation and uncertainty retention.
use super::{Error, io, owner_retain::RetainCause, owner_runtime::Runtime};
use hf_domain::{process::ProcessExit, task_runtime::WriterOperation};
use hf_platform::{process::CaptureReader, task_runtime::settlement::OwnerSettlement};
use std::time::Duration;
#[cfg(test)]
#[path = "owner_loop_tests.rs"]
mod tests;
impl Runtime {
    pub(super) fn tick(&mut self) -> Result<bool, Error> {
        let reader = self.reader.as_ref().ok_or(Error::Refused)?;
        let progress = reader.view().snapshot();
        let failed = progress.stdout.error.is_some() || progress.stderr.error.is_some();
        // A full queue is a capacity loss, not a discard request: the queued batches are
        // still exchanged and the agent's input is closed once.
        if failed || (progress.discard && !progress.overflowed) {
            return Err(Error::Poisoned);
        }
        if progress.overflowed {
            self.close_agent_input()?;
        }
        if let Ok(batch) = self.reader.as_ref().ok_or(Error::Refused)?.try_recv() {
            self.exchange_batch(batch)?;
        }
        let exit = self.agent.as_mut().ok_or(Error::Refused)?.try_wait()?;
        if exit != ProcessExit::Unobserved {
            self.close_agent_input()?;
            if self.reader.as_ref().is_some_and(CaptureReader::is_finished) {
                return self.settle_exited();
            }
        } else {
            self.control_cancel(std::time::Instant::now())?;
            self.control_idle()?;
            self.collect_survivors()?;
        }
        Ok(false)
    }
    fn close_agent_input(&mut self) -> Result<(), Error> {
        if !self.input_closed {
            self.agent.as_mut().ok_or(Error::Refused)?.close_stdin();
            self.input_closed = true;
        }
        Ok(())
    }
    fn exchange_batch(&mut self, batch: hf_platform::process::CaptureBatch) -> Result<(), Error> {
        if Some(&batch.origin) != self.origin.as_ref() {
            return Err(Error::Refused);
        }
        exchange_capture_batch(batch, self.stdout_end, self.stderr_end, |operation| {
            self.exchange(operation).map(|_| ())
        })
    }
    /// The agent exited and the reader finished: publish the settlement when every
    /// delivered byte is committed. Returns true when the terminal was acknowledged.
    fn settle_exited(&mut self) -> Result<bool, Error> {
        let reader = self.reader.as_mut().ok_or(Error::Refused)?;
        if self.reader_final.is_none() {
            self.reader_final = Some(reader.join_finished()?);
        }
        let final_value = self.reader_final.as_ref().ok_or(Error::Refused)?;
        let progress = &final_value.progress;
        // Empty FIFO is checked without consuming an uncommitted batch by the proof.
        if self.stdout_end != progress.stdout.enqueued
            || self.stderr_end != progress.stderr.enqueued
        {
            return Ok(false);
        }
        let ends = (self.stdout_end, self.stderr_end, self.input_bytes);
        let (agent, reader, origin) = (
            self.agent.as_ref().ok_or(Error::Refused)?,
            self.reader.as_ref().ok_or(Error::Refused)?,
            self.origin.as_ref().ok_or(Error::Refused)?,
        );
        let binding = self.source_binding.clone().ok_or(Error::Refused)?;
        let proof = if progress.overflowed {
            OwnerSettlement::qualify_with_loss(agent, reader, origin, ends, binding)?
        } else {
            OwnerSettlement::qualify(agent, reader, origin, ends, binding)?
        };
        self.final_scan()?;
        let ack = self.exchange(proof.finish_operation(super::timestamp()?))?;
        if !ack.terminal {
            return Err(Error::Refused);
        }
        Ok(true)
    }
    pub(super) fn retain_uncertain(&mut self, cause: RetainCause) -> ! {
        if let Some(reader) = &self.reader {
            reader.discard_capture();
        }
        self.record_retained_cause(cause);
        loop {
            #[cfg(test)]
            super::seams::owner_retained(self);
            if let Some(reader) = &self.reader {
                while reader.try_recv().is_ok() {}
                if reader.is_finished() {
                    let _ = self.reader.as_mut().map(CaptureReader::join_finished);
                }
            }
            if let Some(agent) = &mut self.agent {
                if self.reader.is_none() {
                    let _ = agent.pump(io::deadline(), 32768);
                }
                let _ = agent.try_wait();
            }
            if let Some(discovery) = &mut self.discovery
                && let Some(probe) = discovery.pending_probe()
            {
                let _ = probe.pump(io::deadline(), 32768);
                let _ = probe.try_wait();
            }
            if let Some(writer) = &mut self.writer {
                writer.drain_step();
                let _ = writer.try_wait();
            }
            self.entry.channel().discard_step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    pub(super) fn settle_writer(&mut self) -> Result<(), Error> {
        self.settle_writer_until(None)
    }
    /// The settlement wait of the NotStarted branch, bounded by the shared startup deadline.
    pub(super) fn settle_writer_by(&mut self, deadline: std::time::Instant) -> Result<(), Error> {
        self.settle_writer_until(Some(deadline))
    }
    fn settle_writer_until(&mut self, deadline: Option<std::time::Instant>) -> Result<(), Error> {
        let writer = self.writer.as_mut().ok_or(Error::Refused)?;
        loop {
            let exit = writer.try_wait()?;
            let drained = writer.drain_step();
            let out = matches!(
                drained.stdout.as_ref().map(|s| &s.read),
                Some(hf_platform::task_runtime::channel::DiscardRead::Eof)
            );
            let err = matches!(drained.stderr, super::StderrDrain::Eof);
            if exit == ProcessExit::Code(0) && out && err {
                return Ok(());
            }
            if exit != ProcessExit::Unobserved && exit != ProcessExit::Code(0) {
                return Err(Error::Refused);
            }
            if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                return Err(Error::Poisoned);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Exchanges each nonempty pipe in the owner's serialized same-batch order.
fn exchange_capture_batch(
    batch: hf_platform::process::CaptureBatch,
    stdout_end: u64,
    stderr_end: u64,
    mut exchange: impl FnMut(WriterOperation) -> Result<(), Error>,
) -> Result<(), Error> {
    if !batch.stdout.is_empty() {
        exchange(WriterOperation::Capture {
            stderr: false,
            offset: stdout_end,
            bytes: batch.stdout,
        })?;
    }
    if !batch.stderr.is_empty() {
        exchange(WriterOperation::Capture {
            stderr: true,
            offset: stderr_end,
            bytes: batch.stderr,
        })?;
    }
    Ok(())
}
