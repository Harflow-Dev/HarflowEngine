//! Detached original owner: one child waiter, independent reader and original writer.
use super::{
    Error, OwnerEntry, io,
    owner_retain::{Phase, RetainCause, StartupStep},
    writer_slot::WriterSlot,
};
use hf_domain::task_runtime::*;
use hf_platform::{
    backend_launch::PathBackendDiscovery,
    process::{CaptureOrigin, CaptureReader, RetainedOwnedChild},
};
use std::{path::PathBuf, time::Duration};
pub(super) struct Runtime {
    pub(super) entry: OwnerEntry,
    pub(super) prompt_policy: hf_domain::launch_options::ClaudePromptPolicy,
    pub(super) writer: Option<WriterSlot>,
    pub(super) agent: Option<RetainedOwnedChild>,
    pub(super) reader: Option<CaptureReader>,
    pub(super) reader_final: Option<hf_platform::process::ReaderFinal>,
    pub(super) discovery: Option<PathBackendDiscovery<hf_storage::Sha256Digest>>,
    pub(super) envelope: Option<WriterEnvelope>,
    pub(super) origin: Option<CaptureOrigin>,
    pub(super) intent: Option<LaunchIntentCreate>,
    pub(super) input_bytes: u64,
    pub(super) stdout_end: u64,
    pub(super) stderr_end: u64,
    pub(super) input_closed: bool,
    pub(super) idle: super::owner_idle::IdleState,
    pub(super) source_binding: Option<hf_domain::ownership::Digest>,
    pub(super) cause_attempted: bool,
    pub(super) startup_step: Option<StartupStep>,
    pub(super) survivors: super::owner_survivors::Survivors,
    pub(super) cancel: super::owner_cancel::CancelState,
    /// The shared startup deadline: every step up to the Started send is bounded by it.
    pub(super) startup: std::time::Instant,
}
impl Runtime {
    #[cfg(test)]
    pub(super) fn new(entry: OwnerEntry) -> Self {
        Self::with_startup(entry, io::startup_deadline())
    }
    pub(super) fn with_startup(entry: OwnerEntry, startup: std::time::Instant) -> Self {
        Self::with_policy(entry, startup, crate::prompt_policy::selected())
    }
    pub(super) fn with_policy(
        entry: OwnerEntry,
        startup: std::time::Instant,
        prompt_policy: hf_domain::launch_options::ClaudePromptPolicy,
    ) -> Self {
        Self {
            prompt_policy,
            startup,
            entry,
            writer: None,
            agent: None,
            reader: None,
            reader_final: None,
            discovery: None,
            envelope: None,
            origin: None,
            intent: None,
            input_bytes: 0,
            stdout_end: 0,
            stderr_end: 0,
            input_closed: false,
            idle: super::owner_idle::IdleState::default(),
            source_binding: None,
            cause_attempted: false,
            startup_step: None,
            survivors: super::owner_survivors::Survivors::default(),
            cancel: super::owner_cancel::CancelState::new(std::time::Instant::now()),
        }
    }
}

pub fn run_owner(root: PathBuf) -> i32 {
    let startup = io::startup_deadline();
    let entry = match OwnerEntry::enter(&root, startup) {
        Ok(entry) => entry,
        Err(_) => return 1,
    };
    let mut runtime = Runtime::with_startup(entry, startup);
    drive(&mut runtime)
}

/// Runs an initialized owner to settlement; the runtime stays owned by the caller.
pub(super) fn drive(runtime: &mut Runtime) -> i32 {
    match runtime.initialize() {
        Ok(()) => (),
        Err(Error::NotStarted(_)) => return 0,
        Err(error) => runtime.retain_uncertain(
            RetainCause::new(Phase::Start, &error).with_startup_step(runtime.startup_step),
        ),
    }
    loop {
        match runtime.tick() {
            Ok(true) => break,
            Ok(false) => std::thread::sleep(Duration::from_millis(1)),
            Err(error) => runtime.retain_uncertain(RetainCause::new(Phase::Tick, &error)),
        }
    }
    if let Err(error) = runtime.settle_writer() {
        runtime.retain_uncertain(RetainCause::new(Phase::SettleWriter, &error));
    }
    0
}
