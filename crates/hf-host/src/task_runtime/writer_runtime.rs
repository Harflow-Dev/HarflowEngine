//! Original writer process: entry, service loop and permanent-discard retention.
use super::{Error, WriterEntry, io, writer_cause, writer_service::Runtime};
use hf_domain::task_runtime::WriterOperation;
use hf_interfaces::task_runtime::*;
use std::time::{Duration, Instant};
/// How the service loop ended.
pub(super) enum Served {
    Finished,
    OwnerLost,
    /// The source tag of the failure, printed before the writer retains.
    Failed(&'static str),
}
pub fn run_writer() -> i32 {
    let startup = io::startup_deadline();
    let entry = match WriterEntry::enter(startup) {
        Ok(entry) => entry,
        Err(_) => return 1,
    };
    run_entry(entry, startup)
}
/// Runs an entered writer: claim, service and, on any failure, permanent retention.
pub(super) fn run_entry(entry: WriterEntry, startup: Instant) -> i32 {
    match start(entry, startup) {
        Ok(mut runtime) => match serve(&mut runtime) {
            Served::Finished => 0,
            Served::OwnerLost => {
                runtime.close_owner_lost();
                0
            }
            Served::Failed(tag) => {
                writer_cause::emit(tag);
                retain(&mut runtime)
            }
        },
        Err(entry) => retain_entry(*entry),
    }
}
/// Claims and flushes the entry, then builds the runtime. A failure returns the entry.
pub(super) fn start(mut entry: WriterEntry, startup: Instant) -> Result<Runtime, Box<WriterEntry>> {
    if entry.claim_and_queue_ready(startup).is_err() {
        writer_cause::emit("claim");
        return Err(Box::new(entry));
    }
    loop {
        match entry.flush_ready() {
            Ok(true) => break,
            Ok(false) => std::thread::sleep(Duration::from_millis(1)),
            Err(_) => {
                writer_cause::emit("ready_flush");
                return Err(Box::new(entry));
            }
        }
    }
    // Entry ownership must survive all construction failures: initialize in-place below.
    Runtime::new(entry, startup).map_err(|failure| Box::new(failure.1))
}
pub(super) fn serve(runtime: &mut Runtime) -> Served {
    loop {
        let mut tag = "service";
        let result = match runtime.entry.channel().receive_step() {
            Ok(hf_platform::task_runtime::channel::Receive::Pending) => {
                match runtime.entry.writer().maintain_idle(Instant::now()) {
                    Ok(()) => {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(error) => Err(error),
                }
            }
            Ok(hf_platform::task_runtime::channel::Receive::Frame(frame)) => {
                decode_writer_command(io::payload(&frame).unwrap_or(&[]))
                    .map_err(|_| Error::Refused)
                    .and_then(|command| {
                        if matches!(command.operation, WriterOperation::Finish { .. }) {
                            tag = "finish";
                        }
                        runtime.command(command)
                    })
            }
            Ok(hf_platform::task_runtime::channel::Receive::Eof) => {
                return if runtime.clean_owner_loss_boundary() {
                    Served::OwnerLost
                } else {
                    Served::Failed("poisoned")
                };
            }
            Err(error) => {
                if error.kind() == std::io::ErrorKind::UnexpectedEof {
                    tag = "partial_frame";
                }
                Err(Error::Io(error))
            }
        };
        if let Err(error) = result {
            let tag = match error {
                Error::Storage(hf_storage::Error::CommitOutcomeUnknown) => "uncertain_commit",
                Error::Storage(hf_storage::Error::WatermarkUnrecorded) | Error::Poisoned => {
                    "poisoned"
                }
                _ => tag,
            };
            return Served::Failed(runtime.failure_tag.unwrap_or(tag));
        }
        if runtime.terminal || runtime.not_started {
            runtime.entry.writer().maintain_final();
            return Served::Finished;
        }
    }
}
fn retain(runtime: &mut Runtime) -> ! {
    runtime.entry.writer().poison();
    if let Some(raw) = &mut runtime.raw {
        raw.poison();
    }
    loop {
        #[cfg(test)]
        super::seams::writer_retained(runtime);
        runtime.entry.channel().discard_step();
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn retain_entry(mut entry: WriterEntry) -> i32 {
    entry.writer().poison();
    loop {
        #[cfg(test)]
        super::seams::entry_retained(&mut entry);
        entry.channel().discard_step();
        std::thread::sleep(Duration::from_millis(1));
    }
}
