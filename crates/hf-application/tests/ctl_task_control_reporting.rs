#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The reporting read that follows a committed cancel request.
use hf_application::ctl::task_control::{ControlFailure, ControlTarget, TaskControlPort, cancel};
use hf_domain::{
    ctl::caller::PidObservation,
    process::ProcessIdentity,
    survivor::{ReportingBinding, ReportingContext},
    task_lifecycle::CancelRequestOutcome,
    task_read::TaskId,
};
use std::cell::RefCell;

const TASK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";

struct Port {
    request: Result<(CancelRequestOutcome, String), ControlFailure>,
    binding: Option<ReportingBinding>,
    override_reporting: bool,
    calls: RefCell<Vec<String>>,
}

impl Port {
    fn new(binding: Option<ReportingBinding>) -> Self {
        Self {
            request: Ok((
                CancelRequestOutcome::AlreadyTerminal {
                    status: "completed".into(),
                },
                "2026-11-20T10:00:00Z".into(),
            )),
            binding,
            override_reporting: true,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl TaskControlPort for Port {
    fn authorize(&self) -> Result<(), ControlFailure> {
        self.calls.borrow_mut().push("authorize".into());
        Ok(())
    }
    fn resolve(&self, _: &str) -> Result<ControlTarget, ControlFailure> {
        self.calls.borrow_mut().push("resolve".into());
        Ok(ControlTarget {
            id: TaskId::new(TASK.into()).unwrap(),
            resolved_from: None,
            process: None,
        })
    }
    fn request_cancel(
        &self,
        _: &ControlTarget,
    ) -> Result<(CancelRequestOutcome, String), ControlFailure> {
        self.calls.borrow_mut().push("request".into());
        self.request.clone()
    }
    fn observe_process(&self, _: u32) -> PidObservation {
        PidObservation::Unknown
    }
    fn reporting(&self, target: &ControlTarget) -> Option<ReportingBinding> {
        if !self.override_reporting {
            return None;
        }
        self.calls
            .borrow_mut()
            .push(format!("reporting:{}", target.id.as_str()));
        self.binding.clone()
    }
}

fn bound() -> ReportingBinding {
    ReportingBinding::Bound(ReportingContext {
        status: "running".into(),
        attempt: "0123456789abcdef0123456789abcdef".into(),
        child: ProcessIdentity::new(321, 1_700_000_000, 5, BOOT.into()).unwrap(),
        evidence: None,
    })
}

#[test]
fn the_binding_is_read_once_after_the_request_commits() {
    let port = Port::new(Some(bound()));
    let reply = cancel(&port, TASK).unwrap();
    assert_eq!(reply.reporting, Some(bound()));
    assert_eq!(
        *port.calls.borrow(),
        [
            "authorize",
            "resolve",
            "request",
            &format!("reporting:{TASK}")
        ]
    );
}

#[test]
fn a_failed_or_refused_read_leaves_the_committed_cancel_intact() {
    let port = Port::new(None);
    let reply = cancel(&port, TASK).unwrap();
    assert_eq!(reply.reporting, None);
    assert!(matches!(
        reply.outcome,
        CancelRequestOutcome::AlreadyTerminal { .. }
    ));
}

#[test]
fn a_port_that_does_not_report_yields_no_binding() {
    let mut port = Port::new(Some(bound()));
    port.override_reporting = false;
    assert_eq!(cancel(&port, TASK).unwrap().reporting, None);
}

#[test]
fn nothing_is_read_when_the_request_itself_fails() {
    let mut port = Port::new(Some(bound()));
    port.request = Err(ControlFailure::Unknown("outcome unknown".into()));
    assert!(cancel(&port, TASK).is_err());
    assert!(
        !port
            .calls
            .borrow()
            .iter()
            .any(|c| c.starts_with("reporting"))
    );
}
