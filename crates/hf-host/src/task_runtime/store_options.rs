//! Writer options of the host's store handles: the checkpoint policy each role names,
//! with the platform flush for `DEFAULT_DURABILITY` as the commit-watermark flush.
use hf_platform::durability::{DEFAULT_DURABILITY, port};
use hf_storage::WriterOptions;

/// `WriterOptions::suppressed()` with the default durability: the dispatcher, the owner's
/// validation open, readers, watchers and fixtures never checkpoint.
pub fn suppressed() -> WriterOptions {
    WriterOptions::suppressed().with_flush(port(DEFAULT_DURABILITY))
}

/// `suppressed()` whose `io.lock` acquisitions (the open and every commit) are retried while
/// `Busy`, before any effect, until `cutoff`. The run's dispatcher uses the cutoff of its
/// busy retries, so nothing it starts after that instant can eat the launch reserve; the
/// owner's validation open uses the owner's shared startup deadline (30 seconds from its
/// start) less the commit reserve.
pub fn validation(cutoff: std::time::Instant) -> WriterOptions {
    suppressed().with_io_cutoff(cutoff)
}

/// `WriterOptions::owner_idle()` with the default durability: the task writer checkpoints
/// from its idle loop and bounds `-wal` for the lifetime of its handle.
pub fn writer() -> WriterOptions {
    WriterOptions::owner_idle().with_flush(port(DEFAULT_DURABILITY))
}
