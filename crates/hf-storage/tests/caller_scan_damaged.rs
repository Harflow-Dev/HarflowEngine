#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The related-caller scan: the plain D17 gate scan omits a task whose facts row is
//! damaged, the registration scan returns it with no decidable start identity.
mod common;
mod fixture_support;
mod task_writer_support;
use fixture_support::{A, B, C, later, tid, world};
use hf_domain::ctl::task_rows::CallerRow;
use task_writer_support::{create, process, put, running};

const DAMAGE: &str = "UPDATE task_facts SET valid=0, backend=NULL, repo_path=NULL, session_id=NULL, \
    status=NULL, exit_code=NULL, started_at=NULL, started_at_us=NULL, finished_at=NULL, \
    finished_at_us=NULL, output_drained=NULL, title=NULL, model=NULL, continuation_of=NULL, \
    chain_root=NULL WHERE id=?1";

fn running_on(id: &str, pid: u32) -> hf_storage::TaskCreate {
    let mut task = running(id);
    task.process = Some(process(pid));
    task
}

fn damage(w: &fixture_support::World, id: &str) {
    w.raw().execute(DAMAGE, [id]).unwrap();
}

fn scan(
    w: &fixture_support::World,
    damaged: bool,
    ancestors: &[u32],
    limit: Option<usize>,
) -> Vec<CallerRow> {
    w.session()
        .snapshot(later(30), |snapshot| {
            if damaged {
                snapshot.related_callers_with_damaged(-1, ancestors, limit)
            } else {
                snapshot.related_callers(-1, ancestors, limit)
            }
        })
        .unwrap()
}

fn ids(rows: &[CallerRow]) -> Vec<&str> {
    rows.iter().map(|row| row.task.as_str()).collect()
}

#[test]
fn the_plain_scan_omits_a_damaged_related_task_and_the_registration_scan_returns_it() {
    let w = world();
    put(&w, &running_on(A, 500));
    put(&w, &running_on(B, 500));
    damage(&w, B);
    let plain = scan(&w, false, &[500], Some(100));
    assert_eq!(ids(&plain), [A]);
    assert_eq!(plain[0].process.start, Some(fixture_support::identity(500)));
    let wide = scan(&w, true, &[500], Some(100));
    assert_eq!(ids(&wide), [A, B]);
    assert_eq!(wide[0], plain[0], "a valid row reads the same in both");
    assert_eq!(wide[1].process.pid, 500);
    assert_eq!(wide[1].process.start, None, "a damaged row has no identity");
    assert_eq!(wide[1].exit_code, None);
    assert_eq!(wide[1].status, "");
}

#[test]
fn a_damaged_task_that_is_not_related_or_a_finished_one_is_never_returned() {
    let w = world();
    put(&w, &running_on(A, 500));
    put(&w, &running_on(B, 600));
    damage(&w, B);
    let mut finished = create(C, "completed", Some(0), "p");
    finished.process = Some(process(500));
    put(&w, &finished);
    for damaged in [false, true] {
        assert_eq!(
            ids(&scan(&w, damaged, &[500], Some(100))),
            [A],
            "damaged={damaged}"
        );
    }
    // Related by its own pid, the damaged task appears only in the wide scan.
    assert_eq!(ids(&scan(&w, true, &[600], Some(100))), [B]);
    assert!(scan(&w, false, &[600], Some(100)).is_empty());
    // No ancestors: nothing is related.
    assert!(scan(&w, true, &[], Some(100)).is_empty());
}

#[test]
fn a_process_row_without_a_task_row_is_returned_by_both_scans_undecided() {
    let w = world();
    w.raw()
        .execute(
            "INSERT INTO task_processes(task,pid,start_seconds,start_micros,boot_uuid,pgid) \
             VALUES(?1,500,1,2,'01234567-89ab-cdef-0123-456789abcdef',NULL)",
            [A],
        )
        .unwrap();
    for damaged in [false, true] {
        let rows = scan(&w, damaged, &[500], Some(100));
        assert_eq!(ids(&rows), [A], "damaged={damaged}");
        assert_eq!(rows[0].process.start, None);
    }
}

#[test]
fn the_registration_scan_returns_at_most_the_limit_plus_one_and_all_without_a_limit() {
    let w = world();
    for id in [A, B, C] {
        put(&w, &running_on(id, 500));
    }
    damage(&w, B);
    assert_eq!(ids(&scan(&w, true, &[500], Some(1))), [A, B]);
    assert_eq!(ids(&scan(&w, true, &[500], Some(2))), [A, B, C]);
    assert_eq!(ids(&scan(&w, true, &[500], None)), [A, B, C]);
    assert_eq!(ids(&scan(&w, false, &[500], None)), [A, C]);
    let _ = tid(A);
}
