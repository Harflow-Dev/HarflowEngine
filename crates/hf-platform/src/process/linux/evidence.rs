//! Pure verdicts over observation evidence, so every failure mode is testable on any host.
//! A definitive verdict needs equal, valid boot ids around the observation.
use super::stat::{Stat, StatRead, encode_start, read_boot, read_stat};
use hf_domain::{
    ctl::caller::PidObservation,
    process::{IdentityObservation, ProcessIdentity},
};
use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
use std::path::Path;

/// Everything seen while observing one pid.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Evidence {
    pub pid: u32,
    pub boot_before: Option<String>,
    pub stat: StatRead,
    /// The presence probe, taken only when the stat read failed.
    pub probe: Option<Result<(), Errno>>,
    pub boot_after: Option<String>,
}

/// Process states that denote a live process. `X`, `x`, `K` and unknown letters are not.
fn is_live(state: u8) -> bool {
    matches!(state, b'R' | b'S' | b'D' | b'T' | b't' | b'W' | b'I' | b'P')
}

/// Collects evidence for `pid`: boot id, stat, a signal-less presence probe on failure,
/// and the boot id again.
pub(crate) fn gather(root: &Path, pid: u32) -> Evidence {
    let boot_before = read_boot(root);
    let stat = read_stat(root, pid);
    let probe = matches!(stat, StatRead::Unreadable(_)).then(|| match i32::try_from(pid) {
        Ok(native) => kill(Pid::from_raw(native), None),
        Err(_) => Err(Errno::EINVAL),
    });
    Evidence {
        pid,
        boot_before,
        stat,
        probe,
        boot_after: read_boot(root),
    }
}

/// The boot id when both reads are valid and equal.
fn stable_boot(evidence: &Evidence) -> Option<String> {
    let normalize = |raw: &Option<String>| {
        ProcessIdentity::new(2, 1, 0, raw.clone()?)
            .ok()
            .map(|identity| identity.boot_uuid().to_owned())
    };
    let before = normalize(&evidence.boot_before)?;
    (Some(&before) == normalize(&evidence.boot_after).as_ref()).then_some(before)
}

fn identity_from(stat: &Stat, boot: String) -> Option<ProcessIdentity> {
    let (seconds, micros) = encode_start(stat.starttime);
    ProcessIdentity::new(stat.pid, seconds, micros, boot).ok()
}

/// The identity for a live or zombie process, as on macOS where a zombie keeps its info.
pub(crate) fn identity_of(evidence: &Evidence) -> Option<ProcessIdentity> {
    let boot = stable_boot(evidence)?;
    match &evidence.stat {
        StatRead::Parsed(stat)
            if stat.pid == evidence.pid && (is_live(stat.state) || stat.state == b'Z') =>
        {
            identity_from(stat, boot)
        }
        _ => None,
    }
}

/// Only a failed stat read plus an ESRCH probe under a stable boot proves absence.
fn proved_absent(evidence: &Evidence) -> bool {
    matches!(evidence.stat, StatRead::Unreadable(_))
        && evidence.probe == Some(Err(Errno::ESRCH))
        && stable_boot(evidence).is_some()
}

/// The verdict for a recorded identity.
pub(crate) fn identity_observation(
    expected: &ProcessIdentity,
    evidence: &Evidence,
) -> IdentityObservation {
    match identity_of(evidence) {
        Some(actual) if actual == *expected => IdentityObservation::Matching,
        Some(_) => IdentityObservation::Mismatch,
        None if proved_absent(evidence) => IdentityObservation::Dead,
        None => IdentityObservation::Unknown,
    }
}

/// The observation of one pid for the process view.
pub(crate) fn pid_observation(evidence: &Evidence) -> PidObservation {
    let Some(boot) = stable_boot(evidence) else {
        return PidObservation::Unknown;
    };
    match &evidence.stat {
        StatRead::Parsed(stat) if stat.pid == evidence.pid && is_live(stat.state) => {
            identity_from(stat, boot).map_or(PidObservation::Unknown, PidObservation::Present)
        }
        StatRead::Parsed(stat) if stat.pid == evidence.pid && stat.state == b'Z' => {
            PidObservation::Zombie
        }
        StatRead::Unreadable(_) if proved_absent(evidence) => PidObservation::Absent,
        _ => PidObservation::Unknown,
    }
}
