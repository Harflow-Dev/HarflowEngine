//! Writer settlement and classified retention after owner-channel loss.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, init_line, text_line},
    harness::{Ctx, Seed, WriterConfig},
    serial_case,
};
use crate::task_runtime::seams::{WriterPoint, WriterTeardownStage};
use hf_application::lease::{LeaseError, LeaseMode};
use hf_domain::process::ProcessExit;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn seeded(name: &str) -> (Ctx, Seed) {
    let ctx = Ctx::new(name);
    let seed = ctx.seed("read", hf_backends::backend_launch::CLAUDE_VERSION);
    (ctx, seed)
}

fn wait_retained(count: &AtomicUsize) {
    let end = Instant::now() + Duration::from_secs(10);
    while count.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < end, "writer did not reach retention");
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_flag(flag: &AtomicBool, what: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while !flag.load(Ordering::Acquire) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn retain_counter(counter: Arc<AtomicUsize>) -> WriterConfig {
    WriterConfig {
        retained: Some(Arc::new(move |runtime| {
            if counter.fetch_add(1, Ordering::AcqRel) == 0 {
                assert!(runtime.local_poisoned());
            }
        })),
        ..WriterConfig::default()
    }
}

fn assert_retained(driver: &mut Driver, count: &AtomicUsize, cause: &str) {
    wait_retained(count);
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(100))
            .is_err()
    );
    assert_eq!(driver.writer.collect_stderr(), Some(cause));
    driver.writer.release_and_join(Duration::from_secs(5));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn clean_owner_eof_after_ack_closes_descriptors_before_hold() {
    require_case(
        "task_runtime::tests::writer_owner_loss::clean_owner_eof_after_ack_closes_descriptors_before_hold",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-clean");
    let order = Arc::new(Mutex::new(Vec::new()));
    let stages = Arc::clone(&order);
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let config = WriterConfig {
        retained: Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::AcqRel);
        })),
        teardown: Some(Arc::new(move |stage, root| {
            let lock = root.join("store.lock");
            let leases = hf_platform::lease::shared();
            match stage {
                WriterTeardownStage::DescriptorsClosed => assert!(
                    matches!(
                        leases.acquire(
                            &lock,
                            LeaseMode::Exclusive,
                            false,
                            Instant::now() + Duration::from_secs(1)
                        ),
                        Err(LeaseError::Busy)
                    ),
                    "the independent hold still excludes an exclusive opener"
                ),
                WriterTeardownStage::HoldDropped => {
                    let exclusive = leases
                        .acquire(
                            &lock,
                            LeaseMode::Exclusive,
                            false,
                            Instant::now() + Duration::from_secs(1),
                        )
                        .unwrap();
                    drop(exclusive);
                }
                WriterTeardownStage::BeforeClose => {}
            }
            stages.lock().unwrap().push(match stage {
                WriterTeardownStage::BeforeClose => "before_close",
                WriterTeardownStage::DescriptorsClosed => "descriptors_closed",
                WriterTeardownStage::HoldDropped => "hold_dropped",
            });
        })),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    driver.capture(&text_line(1));
    let acknowledged = seed.evidence();
    order.lock().unwrap().push("ack_complete");
    driver.writer.sever();

    assert_eq!(driver.wait_finished(), ProcessExit::Code(0));
    assert_eq!(driver.writer.collect_stderr(), Some("owner_lost"));
    assert_eq!(
        *order.lock().unwrap(),
        [
            "ack_complete",
            "before_close",
            "descriptors_closed",
            "hold_dropped"
        ]
    );
    assert_eq!(retained.load(Ordering::Acquire), 0);
    assert_eq!(seed.evidence(), acknowledged, "EOF made no lifecycle write");
    assert_eq!(
        seed.store()
            .read_lifecycle(&seed.binding, super::harness::deadline())
            .unwrap(),
        Some(acknowledged)
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn prepared_writer_exits_cleanly_on_eof_without_creating_a_task() {
    require_case(
        "task_runtime::tests::writer_owner_loss::prepared_writer_exits_cleanly_on_eof_without_creating_a_task",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-prepared");
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let stages = Arc::new(AtomicUsize::new(0));
    let teardown = Arc::clone(&stages);
    let config = WriterConfig {
        retained: Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::AcqRel);
        })),
        teardown: Some(Arc::new(move |_, _| {
            teardown.fetch_add(1, Ordering::AcqRel);
        })),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    let before = seed.evidence();
    assert_eq!(seed.task_status(), None);
    driver.writer.sever();

    assert_eq!(driver.wait_finished(), ProcessExit::Code(0));
    assert_eq!(driver.writer.collect_stderr(), Some("owner_lost"));
    assert_eq!(stages.load(Ordering::Acquire), 3);
    assert_eq!(retained.load(Ordering::Acquire), 0);
    assert_eq!(seed.evidence(), before);
    assert_eq!(seed.task_status(), None);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn owner_loss_before_parent_validation_retains_the_buffered_command() {
    require_case(
        "task_runtime::tests::writer_owner_loss::owner_loss_before_parent_validation_retains_the_buffered_command",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-buffered");
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let armed = Arc::new(AtomicBool::new(false));
    let fail = Arc::clone(&armed);
    let mut config = retain_counter(counter);
    config.writer = Some(Arc::new(move |point, _| {
        point == WriterPoint::BeforeParentCheck && fail.swap(false, Ordering::AcqRel)
    }));
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    armed.store(true, Ordering::Release);
    driver.send_capture(&text_line(1));
    assert_retained(&mut driver, &retained, "owner_lost_buffered");
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn owner_loss_during_ack_send_retains_without_an_acknowledgement() {
    require_case(
        "task_runtime::tests::writer_owner_loss::owner_loss_during_ack_send_retains_without_an_acknowledgement",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-ack");
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let armed = Arc::new(AtomicBool::new(false));
    let fail = Arc::clone(&armed);
    let entered = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&entered);
    let release = Arc::new(AtomicBool::new(false));
    let unblock = Arc::clone(&release);
    let mut config = retain_counter(counter);
    config.writer = Some(Arc::new(move |point, _| {
        if point == WriterPoint::BeforeAckSend && fail.swap(false, Ordering::AcqRel) {
            signal.store(true, Ordering::Release);
            while !unblock.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(1));
            }
        }
        false
    }));
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    let before = seed.evidence();
    armed.store(true, Ordering::Release);
    driver.send_capture(&text_line(1));
    wait_flag(&entered, "writer acknowledgement barrier");
    driver.writer.sever();
    release.store(true, Ordering::Release);
    wait_retained(&retained);
    assert_eq!(driver.writer.collect_stderr(), Some("ack_send"));
    assert_eq!(seed.evidence().revision, before.revision + 1);
    driver.writer.release_and_join(Duration::from_secs(5));
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn partial_frame_eof_retains_the_poisoned_writer() {
    require_case(
        "task_runtime::tests::writer_owner_loss::partial_frame_eof_retains_the_poisoned_writer",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-partial");
    let retained = Arc::new(AtomicUsize::new(0));
    let config = WriterConfig {
        raw_owner_output: true,
        retained: Some(Arc::new({
            let counter = Arc::clone(&retained);
            move |runtime| {
                if counter.fetch_add(1, Ordering::AcqRel) == 0 {
                    assert!(runtime.local_poisoned());
                }
            }
        })),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    driver.writer.write_partial_frame(&[0, 0]);
    driver.writer.sever();
    wait_retained(&retained);
    assert_eq!(driver.writer.collect_stderr(), Some("partial_frame"));
    driver.writer.release_and_join(Duration::from_secs(5));
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn poisoned_writer_does_not_use_the_clean_eof_boundary() {
    require_case(
        "task_runtime::tests::writer_owner_loss::poisoned_writer_does_not_use_the_clean_eof_boundary",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("writer-owner-loss-poisoned");
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let armed = Arc::new(AtomicBool::new(false));
    let poison = Arc::clone(&armed);
    let mut config = retain_counter(counter);
    config.writer = Some(Arc::new(move |point, runtime| {
        if point == WriterPoint::BeforeAckSend && poison.swap(false, Ordering::AcqRel) {
            runtime.entry.writer().poison();
        }
        false
    }));
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    armed.store(true, Ordering::Release);
    driver.send_capture(&text_line(1));
    let ack = driver.receive_ack_within(Duration::from_secs(2)).unwrap();
    assert!(!ack.terminal);
    assert_eq!(retained.load(Ordering::Acquire), 0);
    driver.writer.sever();
    wait_retained(&retained);
    assert_eq!(driver.writer.collect_stderr(), Some("poisoned"));
    driver.writer.release_and_join(Duration::from_secs(5));
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn unpublished_raw_bytes_refuse_the_clean_eof_boundary_without_prior_poison() {
    require_case(
        "task_runtime::tests::writer_owner_loss::unpublished_raw_bytes_refuse_the_clean_eof_boundary_without_prior_poison",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("unpublished");
    let retained = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&retained);
    let armed = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&armed);
    let state = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&state);
    let mut config = retain_counter(counter);
    config.writer = Some(Arc::new(move |point, runtime| {
        if point == WriterPoint::BeforeAckSend && trigger.swap(false, Ordering::AcqRel) {
            let raw = runtime
                .raw
                .as_mut()
                .expect("spawned writer has raw capture");
            assert!(!raw.is_poisoned());
            raw.append(b"unpublished", &[], super::harness::deadline())
                .unwrap();
            let state = (raw.is_poisoned(), raw.is_fully_published());
            *observed.lock().unwrap() = Some(state);
        }
        false
    }));
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    let before = seed.evidence();
    armed.store(true, Ordering::Release);
    let ack = driver.command_with_outcome(
        hf_domain::task_runtime::WriterOperation::PollCancel,
        hf_domain::task_runtime::WriterOutcome::NoRequest,
    );
    assert_eq!(
        ack.outcome,
        hf_domain::task_runtime::WriterOutcome::NoRequest
    );
    assert_eq!(*state.lock().unwrap(), Some((false, false)));
    assert_eq!(retained.load(Ordering::Acquire), 0);
    driver.writer.sever();
    wait_retained(&retained);
    assert_eq!(driver.writer.collect_stderr(), Some("poisoned"));
    driver.writer.release_and_join(Duration::from_secs(5));
    assert_eq!(seed.evidence().revision, before.revision);
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    seed.assert_never_accepted();
}
