use super::support::*;
use crate::fixture_support::{self, later, world};
use hf_domain::task_read::TaskId;

fn prepared(
    world: &crate::fixture_support::World,
    task: &str,
    operation: u8,
    payload_len: usize,
) -> Vec<u8> {
    let mut request = request(&world.store, operation);
    request.payload = vec![operation; payload_len];
    request.digest = digest(&request.payload);
    world
        .store
        .prepare_launch_intent(
            &request,
            &create(task, "bounded dispatch evidence"),
            &IntentGate {
                refuse: false,
                calls: std::cell::Cell::new(0),
            },
            later(5),
        )
        .unwrap();
    request.payload
}

fn task(value: &str) -> TaskId {
    fixture_support::tid(value)
}

#[test]
fn dispatch_binding_is_joined_to_the_exact_task_and_valid_request() {
    let world = world();
    let payload = prepared(&world, fixture_support::A, 71, 128);

    let binding = world
        .session()
        .snapshot(later(5), |snapshot| {
            snapshot.dispatch_binding(&task(fixture_support::A))
        })
        .unwrap()
        .unwrap();

    assert_eq!(binding.task.as_str(), fixture_support::A);
    assert_eq!(binding.request.operation.as_str(), &format!("{:032x}", 71));
    assert_eq!(binding.request.payload, payload);
    assert!(
        world
            .session()
            .snapshot(later(5), |snapshot| {
                snapshot.dispatch_binding(&task("99999999-9999-4999-8999-999999999999"))
            })
            .unwrap()
            .is_none()
    );
}

#[test]
fn stale_lifecycle_generation_and_bad_digest_keep_the_optional_binding_neutral() {
    for corrupt_digest in [false, true] {
        let world = world();
        prepared(&world, fixture_support::A, 72, 128);
        let raw = world.raw();
        raw.execute_batch("PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        if corrupt_digest {
            raw.execute(
                "UPDATE ownership_records SET digest=?1 WHERE operation=?2",
                rusqlite::params!["f".repeat(64), format!("{:032x}", 72)],
            )
            .unwrap();
        } else {
            raw.execute(
                "UPDATE lifecycle_records SET generation=?1 WHERE task=?2",
                rusqlite::params![format!("{:032x}", 99), fixture_support::A],
            )
            .unwrap();
        }
        drop(raw);
        let found = world
            .session()
            .snapshot(later(5), |snapshot| {
                snapshot.dispatch_binding(&task(fixture_support::A))
            })
            .unwrap();
        assert!(found.is_none(), "corrupt_digest={corrupt_digest}");
    }
}

#[test]
fn cached_duplicates_do_not_consume_the_aggregate_payload_budget_twice() {
    let world = world();
    let mut ids = Vec::new();
    let mut expected = Vec::new();
    for index in 0..17u8 {
        let name = format!("d0000000-0000-4000-8000-{:012}", index);
        let payload = prepared(&world, &name, index + 80, 16_000);
        ids.push(name);
        expected.push(payload);
    }

    world
        .session()
        .snapshot(later(5), |snapshot| {
            for index in 0..16 {
                let id = task(&ids[index]);
                let binding = snapshot.dispatch_binding(&id)?.unwrap();
                assert_eq!(binding.request.payload, expected[index]);
                if index == 0 {
                    assert_eq!(snapshot.dispatch_binding(&id)?.unwrap(), binding);
                }
            }
            assert!(snapshot.dispatch_binding(&task(&ids[16]))?.is_none());
            assert!(snapshot.dispatch_binding(&task(&ids[0]))?.is_some());
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_unique_task_budget_neutralizes_only_rows_after_the_128th() {
    let world = world();
    let ids = (0..129u16)
        .map(|index| {
            let name = format!("e0000000-0000-4000-8000-{index:012}");
            prepared(&world, &name, index as u8, 8);
            name
        })
        .collect::<Vec<_>>();

    world
        .session()
        .snapshot(later(5), |snapshot| {
            let first = task(&ids[0]);
            assert!(snapshot.dispatch_binding(&first)?.is_some());
            assert!(
                snapshot.dispatch_binding(&first)?.is_some(),
                "cached duplicate remains visible"
            );
            for id in &ids[1..128] {
                assert!(snapshot.dispatch_binding(&task(id))?.is_some());
            }
            assert!(snapshot.dispatch_binding(&task(&ids[128]))?.is_none());
            assert!(snapshot.dispatch_binding(&first)?.is_some());
            Ok(())
        })
        .unwrap();
}
