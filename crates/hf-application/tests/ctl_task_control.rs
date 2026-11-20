#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Caller order and independent process-liveness decisions for cancel and resume.
use hf_application::ctl::task_control::{
    ControlFailure, ControlTarget, TaskControlPort, cancel, resume,
};
use hf_domain::{
    ctl::task_rows::ProcessRecord, process::ProcessIdentity, task_lifecycle::CancelRequestOutcome,
    task_read::TaskId,
};
use std::cell::RefCell;

const TASK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";

fn identity(seconds: u64) -> ProcessIdentity {
    ProcessIdentity::new(42, seconds, 7, BOOT.into()).unwrap()
}

struct Port {
    authorized: bool,
    target: ControlTarget,
    seen: hf_domain::ctl::caller::PidObservation,
    calls: RefCell<Vec<String>>,
}

impl Port {
    fn new(process: Option<ProcessRecord>) -> Self {
        Self {
            authorized: true,
            target: ControlTarget {
                id: TaskId::new(TASK.into()).unwrap(),
                resolved_from: None,
                process,
            },
            seen: hf_domain::ctl::caller::PidObservation::Unknown,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl TaskControlPort for Port {
    fn authorize(&self) -> Result<(), ControlFailure> {
        self.calls.borrow_mut().push("authorize".into());
        if self.authorized {
            Ok(())
        } else {
            Err(ControlFailure::Refused("caller refused".into()))
        }
    }

    fn resolve(&self, raw: &str) -> Result<ControlTarget, ControlFailure> {
        self.calls.borrow_mut().push(format!("resolve:{raw}"));
        Ok(self.target.clone())
    }

    fn request_cancel(
        &self,
        _: &ControlTarget,
    ) -> Result<(CancelRequestOutcome, String), ControlFailure> {
        self.calls.borrow_mut().push("request".into());
        Ok((
            CancelRequestOutcome::AlreadyTerminal {
                status: "completed".into(),
            },
            "2026-11-20T10:00:00Z".into(),
        ))
    }

    fn observe_process(&self, pid: u32) -> hf_domain::ctl::caller::PidObservation {
        self.calls.borrow_mut().push(format!("observe:{pid}"));
        self.seen.clone()
    }
}

#[test]
fn cancel_authorizes_before_resolution_and_commits_only_after_both() {
    let port = Port::new(None);
    let reply = cancel(&port, TASK).unwrap();
    assert_eq!(reply.target.id.as_str(), TASK);
    assert_eq!(reply.observed_at, "2026-11-20T10:00:00Z");
    assert_eq!(
        *port.calls.borrow(),
        vec![
            "authorize".to_owned(),
            format!("resolve:{TASK}"),
            "request".to_owned()
        ]
    );

    let mut refused = Port::new(None);
    refused.authorized = false;
    assert_eq!(
        cancel(&refused, "unknown"),
        Err(ControlFailure::Refused("caller refused".into()))
    );
    assert_eq!(*refused.calls.borrow(), vec!["authorize".to_owned()]);
}

#[test]
fn resume_resolves_before_text_validation_and_never_spawns() {
    let port = Port::new(None);
    assert_eq!(
        resume(&port, TASK, Some(" \u{001c}\t\n")),
        Err(ControlFailure::InvalidParams(
            "text must be a non-empty string when provided".into()
        ))
    );
    assert_eq!(
        *port.calls.borrow(),
        vec!["authorize".to_owned(), format!("resolve:{TASK}")]
    );

    let too_long = "x".repeat(1_048_577);
    let port = Port::new(None);
    assert!(matches!(
        resume(&port, TASK, Some(&too_long)),
        Err(ControlFailure::InvalidParams(_))
    ));
    assert_eq!(
        *port.calls.borrow(),
        vec!["authorize".to_owned(), format!("resolve:{TASK}")]
    );
}

#[test]
fn resume_counts_unknown_and_zombie_process_observations_as_alive() {
    for seen in [
        hf_domain::ctl::caller::PidObservation::Unknown,
        hf_domain::ctl::caller::PidObservation::Zombie,
        hf_domain::ctl::caller::PidObservation::Present(identity(100)),
    ] {
        let mut port = Port::new(Some(ProcessRecord {
            pid: 42,
            start: Some(identity(100)),
        }));
        port.seen = seen;
        assert!(matches!(
            resume(&port, TASK, None),
            Err(ControlFailure::InvalidParams(message)) if message.contains("still running")
        ));
        assert_eq!(port.calls.borrow().last().unwrap(), "observe:42");
    }
    let mut missing_identity = Port::new(Some(ProcessRecord {
        pid: 42,
        start: None,
    }));
    missing_identity.seen = hf_domain::ctl::caller::PidObservation::Present(identity(100));
    assert!(matches!(
        resume(&missing_identity, TASK, None),
        Err(ControlFailure::InvalidParams(message)) if message.contains("still running")
    ));
}

#[test]
fn resume_uses_raw_process_evidence_even_for_terminal_task_rows() {
    for (record, seen, should_observe) in [
        (
            Some(ProcessRecord {
                pid: 42,
                start: Some(identity(100)),
            }),
            hf_domain::ctl::caller::PidObservation::Absent,
            true,
        ),
        (
            Some(ProcessRecord {
                pid: 42,
                start: Some(identity(100)),
            }),
            hf_domain::ctl::caller::PidObservation::Present(identity(101)),
            true,
        ),
        (None, hf_domain::ctl::caller::PidObservation::Unknown, false),
        (
            Some(ProcessRecord {
                pid: 0,
                start: Some(identity(100)),
            }),
            hf_domain::ctl::caller::PidObservation::Present(identity(100)),
            false,
        ),
    ] {
        let mut port = Port::new(record);
        port.seen = seen;
        assert_eq!(
            resume(&port, TASK, None),
            Err(ControlFailure::InvalidParams(
                "Resume is unavailable in this checkpoint.".into()
            ))
        );
        assert_eq!(
            port.calls
                .borrow()
                .iter()
                .any(|call| call.starts_with("observe:")),
            should_observe,
            "only missing/invalid process records skip the raw observation"
        );
    }
}
