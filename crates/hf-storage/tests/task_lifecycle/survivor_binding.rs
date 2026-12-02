//! The reporting binding read by the status snapshot and the evidence write that feeds it.
use super::support::*;
use crate::{
    fixture_support::{A, B, World, done, later, tid, world},
    task_writer_support::running,
};
use hf_domain::{
    survivor::{ReportingBinding, ReportingContext},
    task_lifecycle::{LifecycleBinding, LifecycleEvidence},
};
use hf_storage::{Error, FixtureProcess};

const PAYLOAD: &[u8] = b"opaque evidence bytes";

fn spawned(tag: u8, task: &str) -> (World, LifecycleEvidence) {
    let world = world();
    let request = request(&world.store, tag);
    let initial = world
        .store
        .prepare_lifecycle(&request, &running(task), &ACCEPT, later(5))
        .unwrap();
    let evidence = claim_child(&world, &initial.binding);
    (world, evidence)
}

fn binding_of(world: &World, task: &str) -> ReportingBinding {
    world
        .session()
        .snapshot(later(5), |snapshot| snapshot.reporting_binding(&tid(task)))
        .unwrap()
}

fn bound(binding: ReportingBinding) -> ReportingContext {
    match binding {
        ReportingBinding::Bound(context) => context,
        other => panic!("expected a bound task, found {other:?}"),
    }
}

fn execute(world: &World, sql: &str) {
    world.raw().execute_batch(sql).unwrap();
}

fn release(world: &World, evidence: &LifecycleEvidence) {
    use hf_domain::{
        ownership::{CaptureAudit, ReleaseProof},
        process::ProcessExit,
    };
    world
        .store
        .ownership_release(
            &evidence.binding.operation,
            &evidence.binding.generation,
            evidence.ownership.revision,
            Some(&evidence.ownership.fence().unwrap()),
            &ReleaseProof::Terminal {
                evidence: id(77),
                owner_dead: true,
                child: process(5000),
                exit: ProcessExit::Code(0),
                drain_complete: true,
                containment_complete: true,
                capture: CaptureAudit::Lossless,
            },
            later(5),
        )
        .unwrap();
}

fn reread(world: &World, binding: &LifecycleBinding) -> LifecycleEvidence {
    world
        .store
        .read_lifecycle(binding, later(5))
        .unwrap()
        .unwrap()
}

#[test]
fn a_task_without_any_row_has_no_binding() {
    assert_eq!(binding_of(&world(), A), ReportingBinding::Absent);
}

#[test]
fn a_legacy_task_with_only_a_process_row_has_no_binding() {
    let world = world();
    let mut task = crate::fixture_support::done(A);
    task.process = Some(FixtureProcess {
        pid: 4242,
        start: Some(crate::fixture_support::identity(4242)),
    });
    world.add(&task);
    assert_eq!(binding_of(&world, A), ReportingBinding::Absent);
    world.add(&done(B));
    assert_eq!(binding_of(&world, B), ReportingBinding::Absent);
}

#[test]
fn a_prepared_or_claimed_task_without_a_child_has_no_binding() {
    let world = world();
    let request = request(&world.store, 20);
    let initial = world
        .store
        .prepare_lifecycle(&request, &running(A), &ACCEPT, later(5))
        .unwrap();
    assert_eq!(binding_of(&world, A), ReportingBinding::Absent);
    world
        .store
        .apply_lifecycle(
            &initial.binding,
            None,
            0,
            &hf_domain::task_lifecycle::LifecycleDelta::OwnerClaimed(owner(30)),
            later(5),
        )
        .unwrap();
    assert_eq!(binding_of(&world, A), ReportingBinding::Absent);
}

#[test]
fn a_binding_of_another_store_generation_is_absent() {
    let (world, _) = spawned(30, A);
    assert!(matches!(binding_of(&world, A), ReportingBinding::Bound(_)));
    execute(
        &world,
        "UPDATE lifecycle_records SET generation='ffffffffffffffffffffffffffffffff'",
    );
    assert_eq!(binding_of(&world, A), ReportingBinding::Absent);
}

#[test]
fn a_lifecycle_row_without_its_ownership_row_is_damaged() {
    let (world, _) = spawned(40, A);
    execute(
        &world,
        "PRAGMA foreign_keys=OFF; DELETE FROM ownership_records",
    );
    assert_eq!(binding_of(&world, A), ReportingBinding::Damaged);
}

#[test]
fn an_attempt_that_is_not_a_generation_token_is_damaged() {
    let (world, _) = spawned(50, A);
    execute(
        &world,
        "UPDATE lifecycle_records SET attempt='not-a-token';
         UPDATE ownership_records SET attempt='not-a-token'",
    );
    assert_eq!(binding_of(&world, A), ReportingBinding::Damaged);
}

#[test]
fn an_undecodable_child_is_damaged_and_never_absent() {
    for child in [
        "'garbage'".to_owned(),
        format!("'{}'", "1".repeat(129)),
        "X'0102'".to_owned(),
        "7".to_owned(),
        "''".to_owned(),
    ] {
        let (world, _) = spawned(60, A);
        execute(
            &world,
            &format!("UPDATE ownership_records SET child={child}"),
        );
        assert_eq!(binding_of(&world, A), ReportingBinding::Damaged, "{child}");
    }
}

#[test]
fn a_running_task_binds_child_attempt_and_status_without_evidence() {
    let (world, evidence) = spawned(70, A);
    let context = bound(binding_of(&world, A));
    assert_eq!(context.status, "running");
    assert_eq!(context.attempt, evidence.binding.attempt.as_str());
    assert_eq!(Some(&context.child), evidence.ownership.child.as_ref());
    assert_eq!(context.child, process(5000));
    // The evidence table does not exist until the first write.
    assert_eq!(context.evidence, None);
    let tables: i64 = world
        .db()
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='task_survivor_evidence'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
}

#[test]
fn released_and_finished_phases_stay_bound_with_the_status_of_the_same_snapshot() {
    let (world, evidence) = spawned(80, A);
    release(&world, &evidence);
    execute(&world, "UPDATE task_facts SET status='completed'");
    let context = bound(binding_of(&world, A));
    assert_eq!(context.status, "completed");
    assert_eq!(context.attempt, evidence.binding.attempt.as_str());
    assert_eq!(context.child, process(5000));
    execute(&world, "UPDATE task_facts SET status='failed'");
    assert_eq!(bound(binding_of(&world, A)).status, "failed");
}

#[test]
fn a_task_without_a_valid_fact_row_has_no_binding() {
    let (world, _) = spawned(90, A);
    execute(
        &world,
        "UPDATE task_facts SET valid=0, backend=NULL, repo_path=NULL, session_id=NULL,
         status=NULL, exit_code=NULL, started_at=NULL, started_at_us=NULL, finished_at=NULL,
         finished_at_us=NULL, output_drained=NULL, title=NULL, model=NULL,
         continuation_of=NULL, chain_root=NULL",
    );
    assert_eq!(binding_of(&world, A), ReportingBinding::Absent);
}

#[test]
fn recorded_evidence_is_read_back_for_the_exact_attempt() {
    let (world, evidence) = spawned(100, A);
    world
        .store
        .record_survivor_evidence(&evidence, PAYLOAD, later(5))
        .unwrap();
    assert_eq!(
        bound(binding_of(&world, A)).evidence.as_deref(),
        Some(PAYLOAD)
    );
    let replaced = b"replacement".to_vec();
    world
        .store
        .record_survivor_evidence(&reread(&world, &evidence.binding), &replaced, later(5))
        .unwrap();
    assert_eq!(bound(binding_of(&world, A)).evidence, Some(replaced));
}

#[test]
fn an_evidence_row_of_another_operation_attempt_or_generation_reads_as_empty() {
    for column in ["operation", "attempt", "generation"] {
        let (world, evidence) = spawned(110, A);
        world
            .store
            .record_survivor_evidence(&evidence, PAYLOAD, later(5))
            .unwrap();
        execute(
            &world,
            &format!(
                "UPDATE task_survivor_evidence SET {column}='{}'",
                "e".repeat(32)
            ),
        );
        let context = bound(binding_of(&world, A));
        assert_eq!(context.evidence, Some(Vec::new()), "{column}");
    }
}

#[test]
fn a_second_prepared_task_does_not_see_the_first_tasks_evidence() {
    let (world, evidence) = spawned(120, A);
    world
        .store
        .record_survivor_evidence(&evidence, PAYLOAD, later(5))
        .unwrap();
    let other = request(&world.store, 130);
    world
        .store
        .prepare_lifecycle(&other, &running(B), &ACCEPT, later(5))
        .unwrap();
    assert_eq!(binding_of(&world, B), ReportingBinding::Absent);
}

#[test]
fn evidence_writes_are_bounded() {
    let (world, evidence) = spawned(140, A);
    for payload in [Vec::new(), vec![b'x'; 16_001]] {
        let error = world
            .store
            .record_survivor_evidence(&evidence, &payload, later(5))
            .unwrap_err();
        assert!(matches!(error, Error::LimitExceeded), "{}", payload.len());
    }
    world
        .store
        .record_survivor_evidence(&evidence, &vec![b'x'; 16_000], later(5))
        .unwrap();
    assert_eq!(bound(binding_of(&world, A)).evidence.unwrap().len(), 16_000);
}

#[test]
fn a_stale_evidence_view_is_refused() {
    let (world, evidence) = spawned(150, A);
    let mut stale = evidence.clone();
    stale.revision += 1;
    let error = world
        .store
        .record_survivor_evidence(&stale, PAYLOAD, later(5))
        .unwrap_err();
    assert!(matches!(error, Error::StaleOwnership), "{error:?}");
    assert_eq!(bound(binding_of(&world, A)).evidence, None);
}

#[test]
fn evidence_cannot_be_written_after_the_task_is_terminal() {
    let (world, evidence) = spawned(160, A);
    world
        .store
        .record_survivor_evidence(&evidence, PAYLOAD, later(5))
        .unwrap();
    execute(&world, "UPDATE task_facts SET status='completed'");
    let current = reread(&world, &evidence.binding);
    let error = world
        .store
        .record_survivor_evidence(&current, b"late", later(5))
        .unwrap_err();
    assert!(matches!(error, Error::OwnershipConflict), "{error:?}");
    assert_eq!(
        bound(binding_of(&world, A)).evidence.as_deref(),
        Some(PAYLOAD)
    );
}

#[test]
fn evidence_cannot_be_written_once_the_ownership_is_released() {
    let (world, evidence) = spawned(170, A);
    release(&world, &evidence);
    // A released lifecycle row is no longer readable as current evidence, so the view
    // taken before the release is the strongest one a writer could hold.
    let error = world
        .store
        .record_survivor_evidence(&evidence, PAYLOAD, later(5))
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::OwnershipConflict | Error::StaleOwnership | Error::InvalidOwnership
        ),
        "{error:?}"
    );
    assert_eq!(bound(binding_of(&world, A)).evidence, None);
}

#[test]
fn a_malformed_evidence_table_reads_as_unusable_evidence_of_the_bound_root() {
    for ddl in [
        // No payload column at all.
        "CREATE TABLE task_survivor_evidence(task TEXT, operation TEXT, attempt TEXT, generation TEXT)",
        // No generation column.
        "CREATE TABLE task_survivor_evidence(task TEXT, operation TEXT, attempt TEXT, payload BLOB)",
    ] {
        let (world, evidence) = spawned(180, A);
        world
            .store
            .record_survivor_evidence(&evidence, PAYLOAD, later(5))
            .unwrap();
        execute(&world, &format!("DROP TABLE task_survivor_evidence; {ddl}"));
        let context = bound(binding_of(&world, A));
        assert_eq!(context.evidence, Some(Vec::new()), "{ddl}");
        assert_eq!(context.child, process(5000), "the binding's root survives");
        assert_eq!(context.attempt, evidence.binding.attempt.as_str());
    }
}

#[test]
fn a_non_text_operation_or_attempt_in_the_binding_row_is_damaged() {
    for sql in [
        "UPDATE lifecycle_records SET attempt=X'aabb'; UPDATE ownership_records SET attempt=X'aabb'",
        "UPDATE lifecycle_records SET attempt=7; UPDATE ownership_records SET attempt=7",
    ] {
        let (world, _) = spawned(190, A);
        execute(&world, sql);
        assert_eq!(binding_of(&world, A), ReportingBinding::Damaged, "{sql}");
    }
}

#[test]
fn a_non_text_operation_in_the_binding_row_is_damaged() {
    let (world, _) = spawned(195, A);
    execute(
        &world,
        "PRAGMA foreign_keys=OFF;
         UPDATE lifecycle_records SET operation=X'aabb'; UPDATE ownership_records SET operation=X'aabb'",
    );
    assert_eq!(binding_of(&world, A), ReportingBinding::Damaged);
}
