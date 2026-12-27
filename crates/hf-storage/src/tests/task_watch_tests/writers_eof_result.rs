//! EOF usage and terminal publication share a fenced transaction.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::{support::Fixture, writers_support::*};
use crate::{EofResultPublication, EventAppend, TerminalPublication};
use hf_application::task_runtime::{EofResultAdmission, EofResultUsage, InvalidIntent};
use hf_domain::{
    process::ProcessExit,
    task_lifecycle::{ExecutionObservation, LifecycleDelta, LifecycleEvidence, ResultWitness},
};

struct Proof<'a>(&'a EventAppend);
impl EofResultAdmission for Proof<'_> {
    fn admit(
        &self,
        _: &LifecycleEvidence,
        _: &ExecutionObservation,
        usage: EofResultUsage<'_>,
    ) -> Result<(), InvalidIntent> {
        if usage.kind != self.0.kind
            || usage.seq != self.0.seq
            || usage.body != self.0.body
            || usage.raw_len != self.0.raw_len
            || usage.truncated
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}

fn event(seq: u64, kind: &str) -> EventAppend {
    let body = format!(r#"{{"kind":"{kind}"}}"#).into_bytes();
    EventAppend {
        seq,
        kind: kind.into(),
        raw_len: body.len() as u64,
        body,
    }
}

fn assert_refused_variants(
    store: &crate::Store,
    fixture: &Fixture,
    at: &LifecycleEvidence,
    fence: &hf_domain::ownership::Fence,
    publication: &TerminalPublication<'_>,
    usage: &EventAppend,
) {
    let proof = Proof(usage);
    let before = snapshot(fixture, TASK);
    for (bad, truncated) in [
        (event(2, "usage"), false),
        (event(1, "other"), false),
        (event(1, "usage"), true),
    ] {
        let eof = EofResultPublication {
            usage: &bad,
            truncated,
            admission: &proof,
        };
        assert!(
            store
                .publish_task_terminal_eof_result(
                    &at.binding,
                    fence,
                    at.revision,
                    publication,
                    &eof,
                    later()
                )
                .is_err()
        );
        assert_quiet(fixture, TASK, &before, "invalid EOF");
        assert!(
            store
                .read_lifecycle(&at.binding, later())
                .unwrap()
                .unwrap()
                .observation
                .result
                .is_none()
        );
        let count: i64 = fixture
            .raw()
            .query_row(
                "SELECT count(*) FROM event_records WHERE task=?1",
                [at.binding.task.as_str()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
    let eof = EofResultPublication {
        usage,
        truncated: false,
        admission: &proof,
    };
    assert!(
        store
            .publish_task_terminal_eof_result(
                &at.binding,
                fence,
                at.revision - 1,
                publication,
                &eof,
                later()
            )
            .is_err()
    );
}

#[test]
fn eof_result_refusals_leave_both_events_and_witness_absent_then_publish_once() {
    let fixture = Fixture::new("writers-eof-result");
    let store = init(&fixture);
    let launch = claimed(&store, 10);
    let spawned = spawn(&store, &launch);
    let fence = spawned.ownership.fence().unwrap();
    let prior = ExecutionObservation {
        stdout_end: 12,
        ..spawned.observation.clone()
    };
    let at = store
        .apply_lifecycle_events(
            &spawned.binding,
            Some(&fence),
            spawned.revision,
            &LifecycleDelta::ObservationCommitted(prior.clone()),
            &crate::LifecycleEventPublication {
                session: None,
                quota: None,
                events: &[],
                capture: &Open,
            },
            later(),
        )
        .unwrap();
    let next = ExecutionObservation {
        result: Some(ResultWitness {
            turn: at.binding.attempt.clone(),
            digest: digest(b"result"),
            source_end: 12,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        ..prior
    };
    let finished = task(TASK, "completed", &launch.intent.prompt, &launch.child);
    let usage = event(1, "usage");
    let terminal = event(2, "task_finished");
    let proof = Proof(&usage);
    let publication = TerminalPublication {
        task: &finished,
        observation: &next,
        event: &terminal,
        capture: &Open,
        settlement: &Open,
        projection: &Open,
    };
    assert_refused_variants(&store, &fixture, &at, &fence, &publication, &usage);
    let eof = EofResultPublication {
        usage: &usage,
        truncated: false,
        admission: &proof,
    };
    let committed = store
        .publish_task_terminal_eof_result(
            &at.binding,
            &fence,
            at.revision,
            &publication,
            &eof,
            later(),
        )
        .unwrap();
    assert_eq!(committed.revision, at.revision + 1);
    assert_eq!(committed.observation.result, next.result);
    assert_eq!(
        committed.observation.normalized_event_bytes,
        usage.raw_len + terminal.raw_len + 2
    );
    let raw = fixture.raw();
    let rows: Vec<(i64, String)> = raw
        .prepare("SELECT seq,kind FROM event_records WHERE task=?1 AND class=0 ORDER BY seq")
        .unwrap()
        .query_map([at.binding.task.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(rows, [(1, "usage".into()), (2, "task_finished".into())]);
}

#[test]
fn eof_result_cut_child() {
    let Some(root) = std::env::var_os("HF_EOF_CUT_ROOT") else {
        return;
    };
    let store = crate::Store::open(
        root,
        crate::Limits::default(),
        later(),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
    let launch = claimed(&store, 10);
    let spawned = spawn(&store, &launch);
    let fence = spawned.ownership.fence().unwrap();
    let prior = ExecutionObservation {
        stdout_end: 12,
        ..spawned.observation.clone()
    };
    let at = store
        .apply_lifecycle_events(
            &spawned.binding,
            Some(&fence),
            spawned.revision,
            &LifecycleDelta::ObservationCommitted(prior.clone()),
            &crate::LifecycleEventPublication {
                session: None,
                quota: None,
                events: &[],
                capture: &Open,
            },
            later(),
        )
        .unwrap();
    let next = ExecutionObservation {
        result: Some(ResultWitness {
            turn: at.binding.attempt.clone(),
            digest: digest(b"result"),
            source_end: 12,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        ..prior
    };
    let finished = task(TASK, "completed", &launch.intent.prompt, &launch.child);
    let usage = event(1, "usage");
    let terminal = event(2, "task_finished");
    let proof = Proof(&usage);
    let publication = TerminalPublication {
        task: &finished,
        observation: &next,
        event: &terminal,
        capture: &Open,
        settlement: &Open,
        projection: &Open,
    };
    let eof = EofResultPublication {
        usage: &usage,
        truncated: false,
        admission: &proof,
    };
    crate::tests::select_stage(std::env::var("HF_EOF_CUT_STAGE").unwrap());
    store
        .publish_task_terminal_eof_result(
            &at.binding,
            &fence,
            at.revision,
            &publication,
            &eof,
            later(),
        )
        .unwrap();
}

struct ChildGuard(std::process::Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn assert_cut_state(fixture: &Fixture, committed: bool) {
    let raw = fixture.raw();
    let text: String = raw
        .query_row(
            "SELECT observation FROM lifecycle_records WHERE task=?1",
            [TASK],
            |r| r.get(0),
        )
        .unwrap();
    let observation = crate::lifecycle_codec::decode(&text).unwrap();
    assert_eq!(observation.result.is_some(), committed);
    assert_eq!(observation.drained, committed);
    let events: Vec<(i64, String)> = raw
        .prepare("SELECT seq,kind FROM event_records WHERE task=?1 AND class=0 ORDER BY seq")
        .unwrap()
        .query_map([TASK], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    if committed {
        assert_eq!(events, [(1, "usage".into()), (2, "task_finished".into())]);
    } else {
        assert!(events.is_empty());
    }
}

#[test]
fn eof_result_commit_cuts_never_expose_partial_events_or_witness() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    for (stage, committed) in [
        ("ownership_before_commit", false),
        ("ownership_after_commit", true),
    ] {
        let fixture = Fixture::new("eof-result-cut");
        drop(init(&fixture));
        let mut child = ChildGuard(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::task_watch_tests::writers_eof_result::eof_result_cut_child",
                    "--nocapture",
                ])
                .env("HF_EOF_CUT_ROOT", fixture.root())
                .env("HF_EOF_CUT_STAGE", stage)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (send, recv) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        loop {
            let line = recv
                .recv_timeout(Duration::from_secs(10))
                .expect("EOF commit stage");
            if line.contains(&format!("STAGE:{stage}")) {
                break;
            }
        }
        assert_cut_state(&fixture, committed);
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_cut_state(&fixture, committed);
    }
}
