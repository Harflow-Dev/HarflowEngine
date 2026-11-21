use super::support::*;
use crate::{
    fixture_support::{A, later, world},
    task_writer_support::running,
};
use hf_domain::{ownership::OwnerClaim, task_lifecycle::LifecycleDelta};
use hf_storage::{Error, Limits};

fn claimed(tag: u8) -> (crate::fixture_support::World, OwnerClaim) {
    let world = world();
    let task = running(A);
    let request = request(&world.store, tag);
    let prepared = world
        .store
        .prepare_lifecycle(&request, &task, &ACCEPT, later(5))
        .unwrap();
    let claim = owner(tag + 30);
    let claimed = world
        .store
        .apply_lifecycle(
            &prepared.binding,
            None,
            0,
            &LifecycleDelta::OwnerClaimed(claim.clone()),
            later(5),
        )
        .unwrap();
    world
        .store
        .apply_lifecycle(
            &prepared.binding,
            claimed.ownership.fence().as_ref(),
            1,
            &LifecycleDelta::ChildRecorded(process(5000 + u32::from(tag))),
            later(5),
        )
        .unwrap();
    (world, claim)
}

fn read_owner(
    world: &crate::fixture_support::World,
    limits: Limits,
) -> Result<Option<hf_domain::ctl::task_rows::TaskRecord>, Error> {
    let session = world.session_with_limits(limits);
    session.snapshot(later(5), |snapshot| {
        snapshot.record(&hf_domain::task_read::TaskId::new(A.into()).unwrap())
    })
}

fn read_unobserved_owner(
    world: &crate::fixture_support::World,
    limits: Limits,
) -> Result<Vec<hf_domain::ctl::task_rows::UnobservedRow>, Error> {
    let session = world.session_with_limits(limits);
    session.snapshot(later(5), |snapshot| snapshot.unobserved_rows(None, 10))
}

#[test]
fn valid_owner_is_joined_and_its_bytes_count_toward_the_row_budget() {
    let (world, claim) = claimed(51);
    let record = read_owner(&world, Limits::default()).unwrap().unwrap();
    assert_eq!(
        record.owner,
        Some(hf_domain::ctl::task_rows::ProcessRecord {
            pid: claim.process.pid(),
            start: Some(claim.process.clone()),
        })
    );

    let (header, status, facts, owner_bytes): (i64, i64, i64, i64) = world
        .db()
        .query_row(
            "SELECT length(h.header),coalesce(length(h.status),0),\
             coalesce(length(CAST(f.backend AS BLOB)),0)+coalesce(length(CAST(f.repo_path AS BLOB)),0)+\
             coalesce(length(CAST(f.session_id AS BLOB)),0)+coalesce(length(CAST(f.status AS BLOB)),0)+\
             coalesce(length(CAST(f.started_at AS BLOB)),0)+coalesce(length(CAST(f.finished_at AS BLOB)),0)+\
             coalesce(length(CAST(f.title AS BLOB)),0)+coalesce(length(CAST(f.model AS BLOB)),0)+\
             coalesce(length(CAST(f.continuation_of AS BLOB)),0)+coalesce(length(CAST(f.chain_root AS BLOB)),0),\
             length(CAST(o.owner_process AS BLOB)) \
             FROM task_facts f JOIN task_headers h ON h.id=f.id \
             JOIN lifecycle_records l ON l.task=f.id \
             JOIN ownership_records o ON o.operation=l.operation WHERE f.id=?1",
            [A],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    let (header, status, facts, owner_bytes) = (
        usize::try_from(header).unwrap(),
        usize::try_from(status).unwrap(),
        usize::try_from(facts).unwrap(),
        usize::try_from(owner_bytes).unwrap(),
    );
    assert!(owner_bytes > 0 && owner_bytes <= 160);
    let total = header + status + facts + owner_bytes + 64;
    let without_owner = Limits {
        max_rows: 128,
        max_bytes: total - owner_bytes,
    };
    assert!(matches!(
        read_owner(&world, without_owner),
        Err(Error::LimitExceeded)
    ));
    let exact = Limits {
        max_rows: 128,
        max_bytes: total,
    };
    assert!(read_owner(&world, exact).unwrap().unwrap().owner.is_some());
}

#[test]
fn unobserved_rows_include_the_same_bound_owner_evidence() {
    let (world, claim) = claimed(61);
    let rows = read_unobserved_owner(&world, Limits::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id.as_str(), A);
    assert_eq!(
        rows[0].owner,
        Some(hf_domain::ctl::task_rows::ProcessRecord {
            pid: claim.process.pid(),
            start: Some(claim.process),
        })
    );
}

#[test]
fn malformed_owner_identity_is_omitted_without_hiding_the_task() {
    let (world, _) = claimed(52);
    world
        .raw()
        .execute(
            "UPDATE ownership_records SET owner_process=?1 WHERE operation=?2",
            rusqlite::params!["{malformed", id(52).as_str()],
        )
        .unwrap();

    let record = read_owner(&world, Limits::default()).unwrap().unwrap();
    assert_eq!(record.facts.id.as_str(), A);
    assert_eq!(record.owner, None);
}

#[test]
fn mismatched_lifecycle_attempt_does_not_borrow_another_owner() {
    let (world, _) = claimed(53);
    world
        .raw()
        .execute(
            "UPDATE lifecycle_records SET attempt=?1 WHERE task=?2",
            rusqlite::params![id(99).as_str(), A],
        )
        .unwrap();

    let record = read_owner(&world, Limits::default()).unwrap().unwrap();
    assert_eq!(record.facts.id.as_str(), A);
    assert_eq!(record.owner, None);
}

#[test]
fn oversized_owner_text_is_refused_before_decoding() {
    let (world, _) = claimed(54);
    let raw = world.raw();
    raw.execute_batch("PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    raw.execute(
        "UPDATE ownership_records SET owner_process=?1 WHERE operation=?2",
        rusqlite::params!["x".repeat(161), id(54).as_str()],
    )
    .unwrap();
    drop(raw);

    let record = read_owner(&world, Limits::default()).unwrap().unwrap();
    assert_eq!(record.facts.id.as_str(), A);
    assert_eq!(record.owner, None);
}

#[test]
fn foreign_or_malformed_owner_rows_are_omitted_without_hiding_the_task() {
    for (tag, mutation) in [
        (
            55,
            "UPDATE lifecycle_records SET generation=?1 WHERE task=?2",
        ),
        (
            56,
            "UPDATE ownership_records SET phase=1,revision=1 WHERE operation=?1",
        ),
        (
            57,
            "UPDATE ownership_records SET release_proof='released' WHERE operation=?1",
        ),
        (
            58,
            "UPDATE ownership_records SET revision=99 WHERE operation=?1",
        ),
        (
            59,
            "UPDATE ownership_records SET owner_process=7 WHERE operation=?1",
        ),
        (
            60,
            "UPDATE ownership_records SET owner_process=CAST(X'FF' AS TEXT) WHERE operation=?1",
        ),
    ] {
        let (world, _) = claimed(tag);
        let raw = world.raw();
        raw.execute_batch("PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        if tag == 55 {
            raw.execute(mutation, [id(99).as_str(), A]).unwrap();
        } else {
            raw.execute(mutation, [id(tag).as_str()]).unwrap();
        }
        drop(raw);

        let record = read_owner(&world, Limits::default()).unwrap().unwrap();
        assert_eq!(record.facts.id.as_str(), A, "tag {tag}");
        assert_eq!(record.owner, None, "tag {tag}");
    }
}
