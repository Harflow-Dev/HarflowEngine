//! A child process held at the existing commit hook models a reply lost after
//! the database commit. The parent only releases the child it started.
use super::*;
use crate::Store;
use hf_domain::resource_ledger::{
    Binding, ExecutionEvidence, Fence, ReleaseEvidence, ReleaseQualification,
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const CHILD_TEST: &str = "tests::resource_ledger::actor::resource_ledger_actor_child";
pub(super) const BEFORE: &str = "resource_ledger_before_commit";
pub(super) const AFTER: &str = "resource_ledger_after_commit";
pub(super) const OPERATION_BUDGET: Duration = Duration::from_secs(10);
pub(super) const PRE_COMMIT_BUDGET: Duration = Duration::from_secs(3);
pub(super) const POST_COMMIT_MARGIN: Duration = Duration::from_millis(250);
const OBSERVER_BOUND: Duration = Duration::from_secs(25);

pub(super) struct Actor {
    child: super::super::StageChild,
    lines: Receiver<Option<String>>,
}

impl Actor {
    pub(super) fn spawn(
        root: &std::path::Path,
        operation: &str,
        hook: &str,
        budget: Duration,
    ) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", CHILD_TEST, "--nocapture"])
            .env("HF_RESOURCE_LEDGER_ROOT", root)
            .env("HF_RESOURCE_LEDGER_OPERATION", operation)
            .env("HF_RESOURCE_LEDGER_HOOK", hook)
            .env(
                "HF_RESOURCE_LEDGER_BUDGET_MS",
                budget.as_millis().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start isolated storage actor");
        let stdout = child.stdout.take().expect("actor stdout");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line.ok()).is_err() {
                    return;
                }
            }
            let _ = sender.send(None);
        });
        Self {
            child: super::super::StageChild(child),
            lines,
        }
    }

    pub(super) fn wait_for(&self, expected: &str) {
        let end = Instant::now() + OBSERVER_BOUND;
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "resource actor timed out before {expected}"
            );
            match self.lines.recv_timeout(remaining) {
                Ok(Some(line)) if line.contains(expected) => return,
                Ok(Some(_)) => {}
                Ok(None) => panic!("resource actor exited before {expected}"),
                Err(RecvTimeoutError::Timeout) => {
                    panic!("resource actor timed out before {expected}")
                }
                Err(RecvTimeoutError::Disconnected) => panic!("resource actor output disconnected"),
            }
        }
    }

    pub(super) fn release(&mut self) {
        let stdin = self.child.0.stdin.as_mut().expect("actor stdin");
        stdin.write_all(b"\n").expect("release commit cut");
        stdin.flush().expect("flush commit cut");
    }

    pub(super) fn outcome(&mut self) -> String {
        let end = Instant::now() + OBSERVER_BOUND;
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "resource actor outcome timed out");
            match self.lines.recv_timeout(remaining) {
                Ok(Some(line)) if line.starts_with("HF_RESOURCE_OUTCOME:") => {
                    let exit_end = Instant::now() + OBSERVER_BOUND;
                    let status = loop {
                        if let Some(status) = self.child.0.try_wait().expect("poll resource actor")
                        {
                            break status;
                        }
                        assert!(Instant::now() < exit_end, "resource actor did not exit");
                        thread::sleep(Duration::from_millis(10));
                    };
                    assert!(status.success());
                    return line;
                }
                Ok(Some(_)) => {}
                Ok(None) => panic!("resource actor exited without an outcome"),
                Err(RecvTimeoutError::Timeout) => panic!("resource actor outcome timed out"),
                Err(RecvTimeoutError::Disconnected) => panic!("resource actor output disconnected"),
            }
        }
    }
}

#[test]
fn resource_ledger_actor_child() {
    let Ok(root) = std::env::var("HF_RESOURCE_LEDGER_ROOT") else {
        return;
    };
    let store = Store::open(
        &root,
        crate::Limits::default(),
        deadline(),
        crate::tests::lease::lease_port(),
    )
    .expect("open actor store");
    let binding = Binding {
        reservation: id(71),
        owner: id(72),
        root: hf_domain::ownership::Id::new(store.identity().generation.clone()).unwrap(),
        attempt: id(73),
    };
    let operation = std::env::var("HF_RESOURCE_LEDGER_OPERATION").unwrap();
    let hook = std::env::var("HF_RESOURCE_LEDGER_HOOK").unwrap_or_else(|_| AFTER.to_owned());
    crate::tests::select_stage(hook);
    let budget_ms = std::env::var("HF_RESOURCE_LEDGER_BUDGET_MS")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let end = Instant::now() + Duration::from_millis(budget_ms);
    let result = match operation.as_str() {
        "acquire" => store
            .resource_acquire(&binding, &names(&["db"]), end)
            .map(|_| ()),
        "release" => store
            .resource_release(
                &ReleaseEvidence {
                    fence: Fence {
                        binding: binding.clone(),
                        sequence: 1,
                        revision: 2,
                    },
                    qualification: ReleaseQualification::TerminalAttempt {
                        binding,
                        execution: ExecutionEvidence::VerifiedEnded,
                    },
                },
                end,
            )
            .map(|_| ()),
        other => panic!("unknown resource operation {other}"),
    };
    println!("HF_RESOURCE_OUTCOME:{result:?}");
    let _ = std::io::stdout().flush();
}
