//! Whether a recorded process is the one running now, bounded by the request deadline.
use crate::ctl::task_reads::ProcessViewPort;
use hf_domain::ctl::{
    caller::{IdentityVerdict, PidObservation, verdict},
    task_rows::ProcessRecord,
};
use std::{cell::RefCell, collections::HashMap, time::Instant};

pub trait Liveness {
    fn verdict(&self, process: &ProcessRecord) -> IdentityVerdict;
}

/// Observes each pid at most once per instance; past the deadline, or when the observation
/// overran it, every verdict is undecidable.
pub struct DeadlineLiveness<'a> {
    port: &'a dyn ProcessViewPort,
    deadline: Instant,
    seen: RefCell<HashMap<u32, PidObservation>>,
}

impl<'a> DeadlineLiveness<'a> {
    pub fn new(port: &'a dyn ProcessViewPort, deadline: Instant) -> Self {
        Self {
            port,
            deadline,
            seen: RefCell::new(HashMap::new()),
        }
    }
}

impl Liveness for DeadlineLiveness<'_> {
    fn verdict(&self, process: &ProcessRecord) -> IdentityVerdict {
        // Past the deadline nothing is decided, a cached observation included.
        if Instant::now() >= self.deadline {
            return IdentityVerdict::Undecidable;
        }
        let observed = self
            .seen
            .borrow_mut()
            .entry(process.pid)
            .or_insert_with(|| {
                // The port's `observe` makes non-blocking syscalls only (`proc_pidinfo`,
                // `kill`), so the deadline check around it bounds the time under `io.lock`.
                let observation = self.port.observe(process.pid);
                if Instant::now() >= self.deadline {
                    PidObservation::Unknown
                } else {
                    observation
                }
            })
            .clone();
        verdict(process.start.as_ref(), &observed)
    }
}
