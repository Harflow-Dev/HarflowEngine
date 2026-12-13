//! The real writer service on a thread: terminal, known-loss and idle-poisoning cases.
use super::{
    driver::{Driver, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status, wait_until},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn saturation_after_durable_result_completes_with_known_loss() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_terminal_cases::saturation_after_durable_result_completes_with_known_loss",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("loss-after-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::Stall)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.capture_known_loss && evidence.observation.observation_gap);
    assert!(evidence.observation.result.is_some());
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert_eq!(
        std::fs::read(driver.raw_file("loss.raw")).unwrap(),
        b"capture-known-loss stall\n"
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn finish_command_to_terminal_ack_for_stall_and_disconnect() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_terminal_cases::finish_command_to_terminal_ack_for_stall_and_disconnect",
    );
    let _serial = serial_case();
    for (name, cause, line) in [
        (
            "loss-stall",
            CaptureLoss::Stall,
            &b"capture-known-loss stall\n"[..],
        ),
        (
            "loss-disconnect",
            CaptureLoss::Disconnect,
            &b"capture-known-loss disconnect\n"[..],
        ),
    ] {
        let (ctx, seed) = seeded(name);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&[init_line(), result_line("\"done\"")].concat());
        // Encoded by the driver, decoded by the writer's top-level decoder, then settled.
        assert!(driver.finish(ProcessExit::Code(0), cause).terminal);
        assert_eq!(std::fs::read(driver.raw_file("loss.raw")).unwrap(), line);
        let evidence = seed.evidence();
        assert!(evidence.observation.capture_known_loss && evidence.observation.observation_gap);
        assert_eq!(status(&seed).as_deref(), Some("completed"));
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn known_loss_recording_failure_retains_without_terminal() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_terminal_cases::known_loss_recording_failure_retains_without_terminal",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("loss-failure");
    let reached = Arc::new(AtomicBool::new(false));
    let flag = reached.clone();
    let config = WriterConfig {
        retained: Some(Arc::new(move |_| flag.store(true, Ordering::Release))),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&init_line());
    // The renamed `loss.raw` fails the known-loss append in `RawCapture::validate`.
    let loss = driver.raw_file("loss.raw");
    std::fs::rename(&loss, loss.with_extension("moved")).unwrap();
    driver.send_finish(ProcessExit::Code(1), CaptureLoss::Stall);
    wait_until("the writer to retain", || reached.load(Ordering::Acquire));
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(200))
            .is_err()
    );
    assert_eq!(status(&seed).as_deref(), Some("running"), "no terminal");
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn zero_exit_without_matched_result_is_failed() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_terminal_cases::zero_exit_without_matched_result_is_failed",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("no-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    let evidence = seed.evidence();
    assert_eq!(evidence.observation.exit, ProcessExit::Code(0));
    assert!(evidence.observation.result.is_none());
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn idle_poisoning_error_retains_writer_without_ack() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_terminal_cases::idle_poisoning_error_retains_writer_without_ack",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("idle-poison");
    let reached = Arc::new(AtomicBool::new(false));
    let flag = reached.clone();
    let config = WriterConfig {
        idle: Some(Arc::new(|| {
            Some(Err(hf_storage::Error::CommitOutcomeUnknown))
        })),
        retained: Some(Arc::new(move |_| flag.store(true, Ordering::Release))),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    wait_until("the writer to retain", || reached.load(Ordering::Acquire));
    driver.send_capture(&init_line());
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(200))
            .is_err()
    );
    seed.assert_never_accepted();
}
