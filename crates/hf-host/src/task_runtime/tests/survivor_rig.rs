//! Scripted discovery, acknowledgement modes and status reads for the survivor owner cases.
//!
//! The rig installs the discovery and acknowledgement seams on the owner thread. A survivor
//! publication is recognised by its acknowledgement: a plain, non-terminal one that leaves the
//! envelope unchanged (captures and spawns advance the revision). A skipped publication is
//! emulated at the owner's acknowledgement boundary; the writer has committed it.
use super::harness::{Act, Probe, deadline, leases};
use crate::task_runtime::{Error, owner_runtime::Runtime, seams};
use hf_domain::{
    process::ProcessIdentity,
    survivor::{ReportingBinding, SurvivorAttribution, SurvivorSample},
    task_runtime::{WriterEnvelope, WriterOutcome},
};
use hf_interfaces::survivor::{Report, project_binding};
use hf_platform::process::Discovery;
use hf_storage::{Limits, ReadSession};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn micros_now() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros(),
    )
    .unwrap()
}

/// What the next scripted discovery finds.
#[derive(Clone, Default)]
pub(super) struct Step {
    pub(super) leaves: Vec<u32>,
    pub(super) truncated: bool,
    pub(super) incomplete: bool,
    /// The newest stamp of every item; the clock when absent.
    pub(super) newest: Option<u64>,
}
impl Step {
    pub(super) fn leaves(pids: &[u32]) -> Self {
        Self {
            leaves: pids.to_vec(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AckMode {
    Pass,
    /// Every survivor publication is acknowledged as skipped.
    Skip,
    /// Only the next survivor publication is acknowledged as skipped.
    SkipOnce,
    /// Every survivor publication fails fatally.
    Fatal,
    /// Only the n-th survivor publication (counting from one) fails fatally.
    FatalOnNth(usize),
}

pub(super) struct Rig {
    pub(super) events: Rc<RefCell<Vec<String>>>,
    pub(super) mode: Rc<Cell<AckMode>>,
    root: Rc<RefCell<Option<ProcessIdentity>>>,
    plan: Rc<RefCell<VecDeque<Step>>>,
}

fn attribution(root: &ProcessIdentity, pid: u32, newest: u64) -> SurvivorAttribution {
    let leaf =
        ProcessIdentity::new(pid, root.start_seconds(), 7, root.boot_uuid().to_owned()).unwrap();
    let sample = |identity: &ProcessIdentity, ppid, at| SurvivorSample {
        identity: identity.clone(),
        ppid,
        zombie: false,
        at,
    };
    SurvivorAttribution {
        name: "scripted probe".into(),
        before: vec![
            sample(&leaf, root.pid(), newest - 11),
            sample(root, 1, newest - 10),
        ],
        after: vec![
            sample(&leaf, root.pid(), newest - 1),
            sample(root, 1, newest),
        ],
    }
}

impl Rig {
    pub(super) fn new() -> Self {
        Self {
            events: Rc::default(),
            mode: Rc::new(Cell::new(AckMode::Pass)),
            root: Rc::default(),
            plan: Rc::default(),
        }
    }

    pub(super) fn plan(&self, steps: impl IntoIterator<Item = Step>) {
        self.plan.borrow_mut().extend(steps);
    }

    pub(super) fn log(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    /// The pause for `OwnerPoint::BeforeDiscover`: records the root and the event first.
    pub(super) fn discover_act(&self, extra: impl Fn(&mut Runtime) + 'static) -> Act {
        let (root, events) = (self.root.clone(), self.events.clone());
        Act::Pause(Box::new(move |runtime| {
            *root.borrow_mut() = runtime
                .agent
                .as_ref()
                .and_then(|agent| agent.registered_identity().cloned());
            events.borrow_mut().push("discover".into());
            extra(runtime);
        }))
    }

    /// A pause that records `name` and then runs `extra`.
    pub(super) fn mark_act(
        &self,
        name: &'static str,
        extra: impl Fn(&mut Runtime) + 'static,
    ) -> Act {
        let events = self.events.clone();
        Act::Pause(Box::new(move |runtime| {
            events.borrow_mut().push(name.into());
            extra(runtime);
        }))
    }

    /// The discovery and acknowledgement seams; keep the result alive for the whole case.
    pub(super) fn install(&self) -> Vec<Box<dyn Any>> {
        let (root, plan) = (self.root.clone(), self.plan.clone());
        let discovery = seams::install_discovery(Rc::new(move || {
            let step = plan.borrow_mut().pop_front().unwrap_or_default();
            let Some(root) = root.borrow().clone() else {
                return Some(Discovery::default());
            };
            let newest = step.newest.unwrap_or_else(|| micros_now() - 1_000);
            Some(Discovery {
                items: step
                    .leaves
                    .iter()
                    .map(|pid| attribution(&root, *pid, newest))
                    .collect(),
                truncated: step.truncated,
                incomplete: step.incomplete,
            })
        }));
        let (events, mode) = (self.events.clone(), self.mode.clone());
        let previous: RefCell<Option<WriterEnvelope>> = RefCell::new(None);
        let published = Cell::new(0usize);
        let ack = seams::install_owner_ack(Rc::new(move |mut ack| {
            let unchanged = previous.borrow().as_ref() == Some(&ack.envelope);
            *previous.borrow_mut() = Some(ack.envelope.clone());
            if ack.terminal {
                events.borrow_mut().push("ack:terminal".into());
            } else if unchanged && ack.outcome == WriterOutcome::Plain {
                published.set(published.get() + 1);
                let skip = match mode.get() {
                    AckMode::Skip => true,
                    AckMode::SkipOnce => {
                        mode.set(AckMode::Pass);
                        true
                    }
                    AckMode::Fatal => {
                        events.borrow_mut().push("ack:survivor-fatal".into());
                        return Err(Error::Refused);
                    }
                    AckMode::FatalOnNth(nth) if nth == published.get() => {
                        events.borrow_mut().push("ack:survivor-fatal".into());
                        return Err(Error::Refused);
                    }
                    AckMode::Pass | AckMode::FatalOnNth(_) => false,
                };
                if skip {
                    ack.outcome = WriterOutcome::SurvivorSkipped;
                    events.borrow_mut().push("ack:survivor-skipped".into());
                } else {
                    events.borrow_mut().push("ack:survivor".into());
                }
            }
            Ok(ack)
        }));
        vec![Box::new(discovery), Box::new(ack)]
    }
}

/// What a status read of the task sees in one snapshot.
pub(super) fn binding(probe: &Probe) -> ReportingBinding {
    let session = ReadSession::open(&probe.root, Limits::default(), deadline(), leases()).unwrap();
    session
        .snapshot(deadline(), |snapshot| {
            snapshot.reporting_binding(&probe.binding.task)
        })
        .unwrap()
}

/// The report of the stored binding with no refresh observations, as a status read renders it.
pub(super) fn report(probe: &Probe, terminal: bool) -> Option<Report> {
    project_binding(&binding(probe), terminal, |_| None, || Some(micros_now()))
}

/// The same read with the real sampler, as the ctl host performs it.
pub(super) fn live_report(probe: &Probe, terminal: bool) -> Option<Report> {
    let sample = |pid| hf_platform::process::sample_survivor(pid, deadline());
    project_binding(&binding(probe), terminal, sample, || Some(micros_now()))
}

pub(super) fn reasons(report: &Report) -> Vec<String> {
    report["coverage_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason.as_str().unwrap().to_owned())
        .collect()
}

pub(super) fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}
