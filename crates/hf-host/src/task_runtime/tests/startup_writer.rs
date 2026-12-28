#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The writer's shared startup budget, through the production `run_entry` with the test as
//! owner: one window covers the intent receive, the first acknowledgement, the Spawn
//! publication and acknowledgement, and the NotStarted commit and reply.
use super::{
    cancel_subprocess::require_case,
    harness::{Ctx, Seed, WriterConfig},
    serial_case,
    startup_rig::{Reply, WriterRig, reply_kind, secs},
};
use crate::task_runtime::Error;
use hf_domain::{
    process::ProcessExit,
    task_runtime::{ProbeAttestation, WriterOperation},
};
use hf_platform::process::{MacIdentity, OwnedSignal, RetainedOwnedChild, SpawnSpec};
use std::time::{Duration, Instant};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;

fn seeded(name: &str) -> (Ctx, Seed) {
    let ctx = Ctx::new(name);
    let seed = ctx.seed("read", VERSION);
    (ctx, seed)
}
fn delayed(seconds: f64) -> WriterConfig {
    WriterConfig {
        exchange_delay: Some(secs(seconds)),
        ..WriterConfig::default()
    }
}
/// A long-lived child standing in for the agent, killed when dropped.
struct Child(RetainedOwnedChild);
impl Child {
    fn start() -> (Self, hf_domain::process::ProcessIdentity) {
        let spec = SpawnSpec {
            executable: "/bin/sleep".into(),
            cwd: std::env::current_dir().unwrap(),
            args: vec!["60".into()],
            environment: Vec::new(),
            capture_limit: 0,
        };
        let end = Instant::now() + Duration::from_secs(20);
        let child = RetainedOwnedChild::spawn(spec, &MacIdentity, end).unwrap();
        let identity = child.registered_identity().cloned().unwrap();
        (Self(child), identity)
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        let end = Instant::now() + Duration::from_secs(2);
        if let Some(identity) = self.0.registered_identity().cloned() {
            let _ = self
                .0
                .request_signal(&identity, &MacIdentity, OwnedSignal::Kill, end);
        }
        while self.0.try_wait().ok() == Some(ProcessExit::Unobserved) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
fn spawn_operation(identity: hf_domain::process::ProcessIdentity) -> WriterOperation {
    WriterOperation::Spawn {
        child: identity,
        started_at: crate::task_runtime::timestamp().unwrap(),
    }
}
fn refusal(ctx: &Ctx, seed: &Seed) -> WriterOperation {
    WriterOperation::NotStarted {
        proof: ProbeAttestation {
            child: ctx.chain.dispatcher.clone(),
            exit: ProcessExit::Code(0),
            backend_digest: seed.invitation.backend.digest.clone(),
            stdout_bytes: 12,
            stderr_bytes: 0,
        },
        reason: "unsupported_version".into(),
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_late_intent_and_a_late_spawn_are_served_inside_the_production_budget() {
    require_case(
        "task_runtime::tests::startup_writer::a_late_intent_and_a_late_spawn_are_served_inside_the_production_budget",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-success");
    let mut rig = WriterRig::spawn(&ctx, &seed, &delayed(2.0), super::startup_rig::secs(30.0));
    rig.ready();
    // The owner sends the intent 6 s after the ready frame (longer than a 5 s window); the
    // Spawn is then answered 2 s late. Both fall inside the one 30 s writer budget.
    std::thread::sleep(secs(6.0));
    rig.send_intent(&seed);
    let ack = rig.ack_within(secs(5.0)).expect("intent acknowledgement");
    assert!(!ack.terminal && !ack.close_input);
    let (_child, identity) = Child::start();
    rig.send(spawn_operation(identity));
    rig.ack_within(secs(5.0)).expect("spawn acknowledgement");
    assert!(rig.began.elapsed() >= secs(8.0));
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert!(rig.wait_tag(secs(0.3)).is_none(), "no failure was reported");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_missing_intent_fails_the_writer_at_its_startup_deadline() {
    require_case(
        "task_runtime::tests::startup_writer::a_missing_intent_fails_the_writer_at_its_startup_deadline",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-no-intent");
    let mut rig = WriterRig::spawn(&ctx, &seed, &WriterConfig::default(), secs(2.0));
    rig.ready();
    let (tag, at) = rig.wait_tag(secs(8.0)).expect("the writer failed");
    assert_eq!(tag, "service");
    assert!(at >= secs(1.9) && at < secs(4.5), "{at:?}");
    assert!(matches!(
        rig.ack_within(secs(0.5)),
        Err(Error::Refused | Error::Poisoned)
    ));
    assert_eq!(seed.task_status(), None);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn startup_expired_before_raw_preparation_fails_the_writer_before_any_task() {
    require_case(
        "task_runtime::tests::startup_writer::startup_expired_before_raw_preparation_fails_the_writer_before_any_task",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-raw-prepare");
    let config = WriterConfig {
        raw_prepare_delay: Some(secs(3.0)),
        ..WriterConfig::default()
    };
    let mut rig = WriterRig::spawn(&ctx, &seed, &config, secs(2.0));
    rig.ready();
    rig.send_intent(&seed);
    // The delay runs before the preparation, so it begins with the window already expired: the
    // writer refuses to go on, names the stage, sends no acknowledgement and publishes nothing.
    let (tag, at) = rig.wait_tag(secs(8.0)).expect("the writer failed");
    assert_eq!(tag, "raw_capture_prepare");
    assert!(at >= secs(2.9), "the delay ran first: {at:?}");
    assert!(rig.ack_within(secs(0.5)).is_err(), "no acknowledgement");
    assert_eq!(seed.task_status(), None, "no task was published");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_spawn_published_after_the_startup_deadline_is_not_committed_or_acknowledged() {
    require_case(
        "task_runtime::tests::startup_writer::a_spawn_published_after_the_startup_deadline_is_not_committed_or_acknowledged",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-spawn-late");
    let mut rig = WriterRig::spawn(&ctx, &seed, &delayed(4.5), secs(3.5));
    rig.ready();
    rig.send_intent(&seed);
    rig.ack_within(secs(5.0)).expect("intent acknowledgement");
    let (_child, identity) = Child::start();
    rig.send(spawn_operation(identity));
    let (tag, at) = rig.wait_tag(secs(8.0)).expect("the writer failed");
    assert!(["service", "poisoned"].contains(&tag), "{tag}");
    assert!(at >= secs(4.4), "the delay ran first: {at:?}");
    assert!(rig.ack_within(secs(0.5)).is_err(), "no acknowledgement");
    assert_eq!(seed.task_status(), None, "no task was published");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_not_started_inside_the_budget_is_committed_and_replied() {
    require_case(
        "task_runtime::tests::startup_writer::a_not_started_inside_the_budget_is_committed_and_replied",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-refusal");
    let mut rig = WriterRig::spawn(&ctx, &seed, &delayed(3.0), secs(30.0));
    rig.ready();
    rig.send_intent(&seed);
    rig.ack_within(secs(5.0)).expect("intent acknowledgement");
    rig.send(refusal(&ctx, &seed));
    let frame = rig.reply_within(secs(5.0)).expect("reply");
    assert_eq!(reply_kind(Some(frame)), Reply::NotStarted);
    assert!(rig.began.elapsed() >= secs(3.0));
    assert_eq!(seed.task_status(), None);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_not_started_committed_after_the_startup_deadline_gets_no_reply() {
    require_case(
        "task_runtime::tests::startup_writer::a_not_started_committed_after_the_startup_deadline_gets_no_reply",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-refusal-late");
    let mut rig = WriterRig::spawn(&ctx, &seed, &delayed(4.5), secs(3.5));
    rig.ready();
    rig.send_intent(&seed);
    rig.ack_within(secs(5.0)).expect("intent acknowledgement");
    rig.send(refusal(&ctx, &seed));
    let (tag, at) = rig.wait_tag(secs(8.0)).expect("the writer failed");
    assert!(["service", "poisoned"].contains(&tag), "{tag}");
    assert!(at >= secs(4.4), "{at:?}");
    assert!(rig.reply_within(secs(0.5)).is_err(), "no reply");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn claude_writer_refuses_probe_stderr() {
    require_case("task_runtime::tests::startup_writer::claude_writer_refuses_probe_stderr");
    let _serial = serial_case();
    let (ctx, seed) = seeded("sw-refusal-stderr");
    let mut rig = WriterRig::spawn(&ctx, &seed, &WriterConfig::default(), secs(10.0));
    rig.ready();
    rig.send_intent(&seed);
    rig.ack_within(secs(5.0)).expect("intent acknowledgement");
    let mut operation = refusal(&ctx, &seed);
    let WriterOperation::NotStarted { proof, .. } = &mut operation else {
        unreachable!();
    };
    proof.stderr_bytes = 1;
    rig.send(operation);
    assert!(rig.reply_within(secs(5.0)).is_err());
    assert_eq!(
        rig.wait_tag(secs(5.0)).expect("writer refusal").0,
        "service"
    );
    assert_eq!(seed.task_status(), None);
}
