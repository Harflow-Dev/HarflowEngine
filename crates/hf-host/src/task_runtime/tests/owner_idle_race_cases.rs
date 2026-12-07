//! Eligibility changes delivered during the owner's confirmed idle permit.
use super::{
    harness::{Ctx, Outcome, Script, WriterConfig, with_case},
    owner_case::{Act, OwnerCase, start_owner_fixture_idle},
    serial_case,
};
use crate::task_runtime::{seams::OwnerPoint, writer_service::Runtime as WriterRuntime};
use hf_domain::{
    owner_policy::Requirement,
    task_runtime::{FixtureIdlePolicy, InputCloseCause},
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!(
        "task_runtime::tests::owner_idle_race_cases::{name}"
    ));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn late_complete_frames_invalidate_the_confirmed_idle_permit() {
    isolated("late_complete_frames_invalidate_the_confirmed_idle_permit");
    let _serial = serial_case();
    let policy = FixtureIdlePolicy {
        requirement: Requirement::Required,
        idle_millis: 40,
    };
    let ctx = Ctx::new("idle-race");
    let seed = ctx.seed_fixture_idle(
        "read,init,text,background_start:job-1,result,gate:a,background_update:job-1,background_notification:job-1,text,result,eofwait,exit:0",
        policy,
    );
    let arrivals = Rc::new(RefCell::new(Vec::<bool>::new()));
    let close_cause = Arc::new(Mutex::new(None));
    let observed_close = close_cause.clone();
    let writer = WriterConfig {
        writer: Some(Arc::new(move |point, runtime: &mut WriterRuntime| {
            if point == crate::task_runtime::seams::WriterPoint::BeforeAckSend
                && runtime.input_close_cause.is_some()
            {
                *observed_close.lock().unwrap() = runtime.input_close_cause;
            }
            false
        })),
        ..WriterConfig::default()
    };
    let script = late_output_script(ctx.cleanup.clone(), arrivals.clone());
    let case = start_owner_fixture_idle(&ctx, &seed, &writer, &script, policy);
    let (outcome, reply) = with_case(&ctx, case, drive_bounded);

    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(
        reply,
        Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task)))
            if task == seed.binding.task.as_str()
    ));
    let arrivals = arrivals.borrow();
    assert!(
        arrivals.len() >= 2,
        "expected cutoff check and later natural check: {arrivals:?}"
    );
    assert!(
        arrivals[0],
        "first check must be the gated open-task permit"
    );
    assert_eq!(
        *close_cause.lock().unwrap(),
        Some(InputCloseCause::Natural),
        "the stale open-task permit must not close stdin"
    );
    let observation = seed.evidence().observation;
    let (stdout, stderr) = ctx.fake.emitted();
    assert_eq!(observation.stdout_end, stdout.len() as u64);
    assert_eq!(observation.stderr_end, stderr.len() as u64);
    assert_eq!(seed.task_status().as_deref(), Some("failed"));
    assert_eq!(
        observation.obligations,
        hf_domain::task_lifecycle::Completeness::Unknown
    );
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert!(!seed.status_text().unwrap().contains("\"summary\":\""));
}

fn late_output_script(
    cleanup: Rc<super::harness::Cleanup>,
    arrivals: Rc<RefCell<Vec<bool>>>,
) -> Rc<Script> {
    let observed = arrivals;
    Rc::new(Script::default()).on(
        OwnerPoint::BeforeIdleCloseCheck,
        Act::Pause(Box::new(move |runtime| {
            let first = observed.borrow().is_empty();
            observed.borrow_mut().push(first);
            assert!(!runtime.input_closed);
            if !first {
                return;
            }
            cleanup.gates.borrow_mut().open("a");
            wait_for_reader_progress(runtime);
        })),
    )
}

fn wait_for_reader_progress(runtime: &mut crate::task_runtime::owner_runtime::Runtime) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let progress = runtime
            .reader
            .as_ref()
            .expect("capture reader")
            .view()
            .snapshot();
        if progress.stdout.enqueued > runtime.stdout_end {
            return;
        }
        assert!(
            Instant::now() < end,
            "late frame did not reach the owner reader"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn drive_bounded(case: &mut OwnerCase) -> Outcome {
    case.runtime.initialize().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if case.runtime.tick().unwrap() {
            return Outcome::Settled(0);
        }
        assert!(
            Instant::now() < end,
            "late-frame eligibility case failed to settle"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
