//! The probe guard: full identities of registered probes and positive exit evidence only.
use super::probes::{Registration, ps_row};
use super::support::observe;
use hf_application::process::IdentityPort;
use hf_domain::process::{IdentityObservation, ProcessIdentity};
use hf_platform::process::MacIdentity;
use std::{
    process::Command,
    time::{Duration, Instant},
};

/// The identity observation, except that a zombie (a probe that exited and awaits its live
/// parent's wait) is positive exit evidence, which the identity port reports as `Unknown`.
fn observe_with_zombies(id: &ProcessIdentity) -> IdentityObservation {
    let seen = observe(id);
    if seen != IdentityObservation::Unknown {
        return seen;
    }
    // A zombie is exit evidence only for this very process: the state and the start time
    // must both match the recorded identity.
    let row = Command::new("/bin/ps")
        .args(["-o", "stat=,lstart=", "-p", &id.pid().to_string()])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .unwrap_or_default();
    let mut parts = row.split_whitespace();
    let zombie = parts.next().is_some_and(|stat| stat.starts_with('Z'));
    let started = parts.collect::<Vec<_>>().join(" ");
    if zombie && started == local_start(id) {
        IdentityObservation::Dead
    } else {
        IdentityObservation::Unknown
    }
}

/// The identity's start time as `ps lstart=` prints it (local time, whitespace squeezed).
fn local_start(id: &ProcessIdentity) -> String {
    let at = i64::try_from(id.start_seconds()).unwrap_or(0);
    let output = Command::new("/bin/date")
        .args(["-r", &at.to_string(), "+%a %b %e %H:%M:%S %Y"])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .unwrap_or_default();
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

type Observer = Box<dyn Fn(&ProcessIdentity) -> IdentityObservation>;

/// Full identities of every registered probe. It never signals: a probe that does not exit
/// within the bound is reported as a failure and left alone.
#[derive(Default)]
pub struct ProbeGuard {
    probes: Vec<(String, ProcessIdentity)>,
    settled: bool,
    /// Replaces the real observation (to inject an `Unknown` in the guard's own test).
    observer: Option<Observer>,
}

impl ProbeGuard {
    /// Cross-checks a registration against this test's own observation, then records the
    /// full identity. `tolerate_reparent` allows the parent to have changed to launchd.
    pub fn record(
        &mut self,
        registration: &Registration,
        tolerate_reparent: bool,
    ) -> ProcessIdentity {
        let (ppid, _, lstart) = ps_row(registration.pid)
            .unwrap_or_else(|| panic!("probe {registration:?} is not observable"));
        assert_eq!(lstart, registration.lstart, "{registration:?}");
        assert!(
            ppid == registration.ppid || (tolerate_reparent && ppid == 1),
            "{registration:?} observed under {ppid}"
        );
        let identity = MacIdentity
            .identity(registration.pid)
            .unwrap_or_else(|| panic!("no identity for {registration:?}"));
        self.probes
            .push((registration.role.clone(), identity.clone()));
        identity
    }

    fn observed(&self, id: &ProcessIdentity) -> IdentityObservation {
        self.observer
            .as_ref()
            .map_or_else(|| observe_with_zombies(id), |f| f(id))
    }

    pub fn with_observer(
        observer: impl Fn(&ProcessIdentity) -> IdentityObservation + 'static,
    ) -> Self {
        let mut guard = Self::default();
        guard.observer = Some(Box::new(observer));
        guard
    }

    pub fn push(&mut self, role: &str, identity: ProcessIdentity) {
        self.probes.push((role.to_owned(), identity));
    }

    /// Positively still running.
    pub fn alive(&self) -> Vec<&(String, ProcessIdentity)> {
        self.probes
            .iter()
            .filter(|(_, id)| self.observed(id) == IdentityObservation::Matching)
            .collect()
    }

    /// Not positively gone: only `Dead` (or a different process at the pid) is exit evidence,
    /// so an `Unknown` observation stays retained.
    pub fn unsettled(&self) -> Vec<&(String, ProcessIdentity)> {
        self.probes
            .iter()
            .filter(|(_, id)| {
                !matches!(
                    self.observed(id),
                    IdentityObservation::Dead | IdentityObservation::Mismatch
                )
            })
            .collect()
    }

    /// Every probe has exited by itself, or the test fails.
    pub fn finish(&mut self, within: Duration) {
        let end = Instant::now() + within;
        while !self.unsettled().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let left: Vec<_> = self
            .unsettled()
            .iter()
            .map(|(role, id)| (role.clone(), id.pid()))
            .collect();
        self.settled = left.is_empty();
        assert!(
            left.is_empty(),
            "unresponsive probes left for the owner: {left:?}"
        );
    }
}
impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if !self.settled {
            let left: Vec<_> = self
                .unsettled()
                .iter()
                .map(|(r, id)| (r.clone(), id.pid()))
                .collect();
            if !left.is_empty() {
                eprintln!("probes still running after the test (never signalled): {left:?}");
            }
        }
    }
}
