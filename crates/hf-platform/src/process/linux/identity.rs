use super::{
    evidence::{gather, identity_observation, identity_of},
    proc_root,
};
use hf_application::process::IdentityPort;
use hf_domain::process::{IdentityObservation, ProcessIdentity};
use std::path::Path;

/// Process identity from `/proc/<pid>/stat` start time and the kernel boot id.
///
/// The start time is boot-relative clock ticks (see `stat::encode_start`), not wall-clock
/// time, so stepping the system clock cannot turn a living process into a mismatch.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinuxIdentity;

/// Identity of `pid` under a proc root; positive pids above 1 only.
pub(crate) fn identity_in(root: &Path, pid: u32) -> Option<ProcessIdentity> {
    i32::try_from(pid).ok().filter(|native| *native > 1)?;
    identity_of(&gather(root, pid))
}

/// Observation of `expected` under a proc root.
pub(crate) fn observe_in(root: &Path, expected: &ProcessIdentity) -> IdentityObservation {
    if i32::try_from(expected.pid()).is_ok_and(|native| native > 1) {
        identity_observation(expected, &gather(root, expected.pid()))
    } else {
        IdentityObservation::Unknown
    }
}

impl IdentityPort for LinuxIdentity {
    fn identity(&self, pid: u32) -> Option<ProcessIdentity> {
        identity_in(proc_root(), pid)
    }

    fn observe(&self, expected: &ProcessIdentity) -> IdentityObservation {
        observe_in(proc_root(), expected)
    }
}

/// Observes the direct parent with start/boot evidence, refusing reparenting races.
/// A bare parent PID is never returned as authentication evidence.
pub fn current_parent_identity() -> Option<ProcessIdentity> {
    let before = nix::unistd::getppid().as_raw();
    let pid = u32::try_from(before).ok().filter(|pid| *pid > 1)?;
    let identity = LinuxIdentity.identity(pid)?;
    if nix::unistd::getppid().as_raw() != before {
        return None;
    }
    let confirmed = LinuxIdentity.identity(pid)?;
    (confirmed == identity && nix::unistd::getppid().as_raw() == before).then_some(identity)
}
