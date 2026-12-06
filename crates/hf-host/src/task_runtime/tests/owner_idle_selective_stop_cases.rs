//! Selective stop transport through the original-owner fixture.
use super::{
    harness::{Ctx, Outcome, Script, WriterConfig, start_owner_fixture_idle, with_case},
    serial_case,
};
use crate::task_runtime::seams;
use hf_domain::{
    owner_policy::Requirement as FixtureRequirement,
    process::ProcessExit,
    task_lifecycle::{Completeness, Requirement as StoredRequirement},
    task_runtime::FixtureIdlePolicy,
};
use std::{
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

const POLICY: FixtureIdlePolicy = FixtureIdlePolicy {
    requirement: FixtureRequirement::Incidental,
    idle_millis: 40,
};

fn drive_bounded(case: &mut super::owner_case::OwnerCase) -> Outcome {
    case.runtime.initialize().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if case.runtime.tick().unwrap() {
            return Outcome::Settled(0);
        }
        assert!(
            Instant::now() < until,
            "fixture did not settle within the test bound"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn owner_idle_selective_stop_writes_once_and_preserves_only_the_measured_order() {
    let _serial = serial_case();
    let ctx = Ctx::new("owner-idle-selective-stop");
    let seed = ctx.seed_fixture_idle("read,init,selective_stop,eofwait,exit:0", POLICY);
    let case = start_owner_fixture_idle(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        POLICY,
    );
    let _target = seams::install_selective_stop_target("task-a".into(), "c".repeat(32));
    let (outcome, reply) = with_case(&ctx, case, drive_bounded);
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(
        matches!(reply, Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task))) if task == seed.binding.task.as_str())
    );
    assert_eq!(ctx.fake.starts(), 1);

    let request = format!(
        "{{\"type\":\"control_request\",\"request_id\":\"{}\",\"request\":{{\"subtype\":\"stop_task\",\"task_id\":\"task-a\"}}}}\n",
        "c".repeat(32),
    );
    assert_eq!(
        std::fs::read(ctx.fake.gates.join("stop-frame")).unwrap(),
        request.as_bytes(),
        "fake accepted exactly one complete stop frame",
    );

    let observation = seed.evidence().observation;
    assert!(observation.input_closed && observation.drained);
    assert_eq!(observation.exit, ProcessExit::Code(0));
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert_eq!(seed.task_status().as_deref(), Some("failed"));

    let (stdout, _) = ctx.fake.emitted();
    let markers: [&[u8]; 6] = [
        b"\"subtype\": \"task_updated\"",
        b"\"status\": \"killed\"",
        b"\"subtype\": \"task_notification\"",
        b"\"status\": \"stopped\"",
        b"\"type\": \"control_response\"",
        b"\"status\": \"completed\"",
    ];
    let positions: Vec<usize> = markers
        .iter()
        .map(|marker| {
            stdout
                .windows(marker.len())
                .position(|window| window == *marker)
                .unwrap()
        })
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    let followup = stdout
        .windows(b"\"id\": \"m9\"".len())
        .position(|window| window == b"\"id\": \"m9\"")
        .unwrap();
    let final_result = stdout
        .windows(b"\"type\": \"result\"".len())
        .rposition(|window| window == b"\"type\": \"result\"")
        .unwrap();
    assert!(positions[5] < followup && followup < final_result);
}
