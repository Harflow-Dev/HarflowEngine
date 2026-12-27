//! Refusal boundaries for ordinary EOF result publication.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::{support::Fixture, writers_support::*};
use crate::{EofResultPublication, EventAppend, TerminalPublication};
use hf_application::task_runtime::{EofResultAdmission, EofResultUsage, InvalidIntent};
use hf_domain::{
    process::ProcessExit,
    task_lifecycle::{
        CancelRequest, ExecutionObservation, LifecycleDelta, LifecycleEvidence, ResultWitness,
    },
};

struct Canonical<'a>(&'a EventAppend);
impl EofResultAdmission for Canonical<'_> {
    fn admit(
        &self,
        _: &LifecycleEvidence,
        _: &ExecutionObservation,
        usage: EofResultUsage<'_>,
    ) -> Result<(), InvalidIntent> {
        let expected = self.0;
        if usage.kind == expected.kind
            && usage.seq == expected.seq
            && usage.body == expected.body
            && usage.raw_len == expected.raw_len
            && !usage.truncated
        {
            Ok(())
        } else {
            Err(InvalidIntent)
        }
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

fn prepare(
    store: &crate::Store,
    case: &str,
) -> (
    Launch,
    LifecycleEvidence,
    hf_domain::ownership::Fence,
    ExecutionObservation,
) {
    let launch = claimed(store, 10);
    let spawned = spawn(store, &launch);
    let mut fence = spawned.ownership.fence().unwrap();
    let prior = ExecutionObservation {
        result: (case == "existing").then(|| ResultWitness {
            turn: spawned.binding.attempt.clone(),
            digest: digest(b"result"),
            source_end: 12,
            success: true,
        }),
        stdout_end: 12,
        capture_known_loss: case == "loss",
        observation_gap: case == "gap",
        ..spawned.observation.clone()
    };
    let mut at = store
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
    if case == "cancel" {
        store
            .request_cancel(
                &CancelRequest {
                    binding: at.binding.clone(),
                    reason: "user_requested".into(),
                    requested_at: "2026-01-10T10:01:00Z".into(),
                },
                later(),
            )
            .unwrap();
        let hf_domain::task_lifecycle::CancelAdoption::Adopted(adopted) = store
            .adopt_cancel_request(&at.binding, &fence, at.revision, later())
            .unwrap()
        else {
            panic!("cancel was not adopted")
        };
        at = *adopted;
        fence = at.ownership.fence().unwrap();
    }
    let prior = at.observation.clone();
    (launch, at, fence, prior)
}

fn assert_absent(
    fixture: &Fixture,
    store: &crate::Store,
    at: &LifecycleEvidence,
    before: &(i64, String),
    case: &str,
) {
    assert_quiet(fixture, TASK, before, case);
    let stored = store.read_lifecycle(&at.binding, later()).unwrap().unwrap();
    assert_eq!(stored.revision, at.revision, "{case}");
    assert_eq!(stored.observation.result, at.observation.result, "{case}");
    let count: i64 = fixture
        .raw()
        .query_row(
            "SELECT count(*) FROM event_records WHERE task=?1",
            [TASK],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0, "{case}");
}

fn refusal_events(case: &str) -> (EventAppend, EventAppend, EventAppend) {
    let canonical = event(1, "usage");
    let mut usage = canonical.clone();
    let mut terminal = event(2, "task_finished");
    if case == "body" {
        usage.body[0] = b' ';
    }
    if case == "usage_cap" {
        usage.body = vec![b'x'; 16_385];
        usage.raw_len = usage.body.len() as u64;
    }
    if case == "terminal_cap" {
        terminal.body = vec![b'x'; 16_385];
        terminal.raw_len = terminal.body.len() as u64;
    }
    (canonical, usage, terminal)
}

#[test]
fn wrong_witness_prior_loss_gap_cancel_and_noncanonical_usage_are_refused() {
    for case in [
        "turn",
        "end",
        "loss",
        "gap",
        "cancel",
        "body",
        "usage_cap",
        "terminal_cap",
        "existing",
        "child",
        "exit",
    ] {
        let fixture = Fixture::new("eof-refusal");
        let store = init(&fixture);
        let (launch, at, fence, prior) = prepare(&store, case);
        let next = ExecutionObservation {
            result: Some(ResultWitness {
                turn: if case == "turn" {
                    id(90)
                } else {
                    at.binding.attempt.clone()
                },
                digest: digest(b"result"),
                source_end: if case == "end" { 11 } else { 12 },
                success: true,
            }),
            exit: ProcessExit::Code(if case == "exit" { 1 } else { 0 }),
            drained: true,
            input_closed: true,
            ..prior
        };
        let child = if case == "child" {
            process(5200)
        } else {
            launch.child.clone()
        };
        let finished = task(TASK, "completed", &launch.intent.prompt, &child);
        let (canonical, usage, terminal) = refusal_events(case);
        let proof = Canonical(if case == "body" { &canonical } else { &usage });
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
        let before = snapshot(&fixture, TASK);
        assert!(
            store
                .publish_task_terminal_eof_result(
                    &at.binding,
                    &fence,
                    at.revision,
                    &publication,
                    &eof,
                    later()
                )
                .is_err(),
            "{case}"
        );
        assert_absent(&fixture, &store, &at, &before, case);
    }
}

#[test]
fn ordinary_event_budget_accepts_exact_boundary_and_refuses_one_byte_over() {
    for over in [0, 1] {
        let fixture = Fixture::new("eof-budget");
        let store = init(&fixture);
        let (launch, at, fence, _) = prepare(&store, "budget");
        let usage = event(1, "usage");
        let terminal = event(2, "task_finished");
        let mut seeded = at.observation.clone();
        seeded.normalized_event_bytes = 64 * 1024 * 1024 - 131_072 - usage.raw_len - 1 + over;
        store
            .write(later(), crate::write_tx::Publish::Nothing, None, |tx| {
                tx.execute(
                    "UPDATE lifecycle_records SET observation=?2 WHERE task=?1",
                    rusqlite::params![
                        at.binding.task.as_str(),
                        crate::lifecycle_codec::encode(&seeded)
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        let at = store.read_lifecycle(&at.binding, later()).unwrap().unwrap();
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
            ..seeded
        };
        let finished = task(TASK, "completed", &launch.intent.prompt, &launch.child);
        let publication = TerminalPublication {
            task: &finished,
            observation: &next,
            event: &terminal,
            capture: &Open,
            settlement: &Open,
            projection: &Open,
        };
        let proof = Canonical(&usage);
        let eof = EofResultPublication {
            usage: &usage,
            truncated: false,
            admission: &proof,
        };
        let before = snapshot(&fixture, TASK);
        let result = store.publish_task_terminal_eof_result(
            &at.binding,
            &fence,
            at.revision,
            &publication,
            &eof,
            later(),
        );
        if over == 0 {
            let published = result.unwrap();
            assert_eq!(published.revision, at.revision + 1);
            assert_eq!(
                published.observation.normalized_event_bytes,
                next.normalized_event_bytes + usage.raw_len + terminal.raw_len + 2
            );
        } else {
            assert!(result.is_err());
            assert_quiet(&fixture, TASK, &before, "ordinary budget exceeded");
            let stored = store.read_lifecycle(&at.binding, later()).unwrap().unwrap();
            assert!(stored.observation.result.is_none());
            let count: i64 = fixture
                .raw()
                .query_row(
                    "SELECT count(*) FROM event_records WHERE task=?1",
                    [TASK],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0);
        }
    }
}
