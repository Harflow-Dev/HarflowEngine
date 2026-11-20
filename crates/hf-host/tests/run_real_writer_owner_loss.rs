#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "run_real_owner_loss/support.rs"]
mod owner_support;
#[path = "run_real_process/mod.rs"]
mod support;

use hf_domain::{
    process::{IdentityObservation, ProcessIdentity},
    workflow::json::Json,
};
use owner_support::start_held;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use support::{Guard, Scratch, alive, cleanup, ctl};

fn status(scratch: &Scratch, task: &str) -> Json {
    let (code, stdout, stderr) = ctl(scratch, "", &["status", task, "--json"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    hf_interfaces::workflow::json_text::parse(&stdout).unwrap()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key} in {value:?}"))
}

fn writer_identity(
    guard: &Guard<'_>,
    owner: &ProcessIdentity,
    agent: &ProcessIdentity,
) -> ProcessIdentity {
    let writers: Vec<_> = guard
        .recorded()
        .iter()
        .filter(|identity| *identity != owner && *identity != agent)
        .cloned()
        .collect();
    assert_eq!(
        writers.len(),
        1,
        "writer identity was ambiguous: {writers:?}"
    );
    writers[0].clone()
}

fn wait_for_writer_exit(writer: &ProcessIdentity) {
    let end = Instant::now() + Duration::from_secs(5);
    let mut observation = support::observe(writer);
    while observation != IdentityObservation::Dead && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        observation = support::observe(writer);
    }
    let report = cleanup(std::slice::from_ref(writer), Duration::ZERO);
    assert_eq!(
        report.exited,
        [writer.pid()],
        "writer did not exit cleanly after owner EOF; last observation={observation:?}, cleanup={report:?}"
    );
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "writer required cleanup after the clean boundary: {report:?}"
    );
}

#[test]
fn owner_death_at_a_quiet_boundary_leaves_no_writer_survivor() {
    let scratch = Scratch::new_at("writer-loss", Path::new("/tmp"));
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let (task, owner, agent) = start_held(&scratch, &mut guard);
    let writer = writer_identity(&guard, &owner, &agent);
    let before = status(&scratch, &task);
    assert!(alive(&owner) && alive(&agent) && alive(&writer));
    assert_eq!(
        field(field(&before, "task"), "status").as_str(),
        Some("running")
    );
    let starts = fs::read_to_string(scratch.dir.join("starts.log")).unwrap();
    assert_eq!(starts.lines().count(), 1, "no child restart is allowed");

    let killed = cleanup(std::slice::from_ref(&owner), Duration::ZERO);
    assert_eq!(
        killed.killed,
        [owner.pid()],
        "owner kill is identity checked"
    );
    assert!(
        alive(&agent),
        "fake agent remains gated and survives owner death"
    );
    wait_for_writer_exit(&writer);

    let after = status(&scratch, &task);
    let task = field(&after, "task");
    assert_eq!(field(task, "status").as_str(), Some("running"));
    assert_eq!(
        field(task, "output_capture").as_str(),
        Some("lost_with_owner")
    );
    assert!(alive(&agent), "writer exit does not signal the fake agent");
    release_and_verify(&mut guard);
}

fn release_and_verify(guard: &mut Guard<'_>) {
    guard.release_gate();
    let expected: Vec<_> = guard.recorded().iter().map(ProcessIdentity::pid).collect();
    let report = guard.finish(Duration::from_secs(4));
    assert!(
        report.kept.is_empty(),
        "unaccounted descendants: {report:?}"
    );
    let mut accounted = report.exited;
    accounted.extend(report.killed);
    let mut expected = expected;
    expected.sort_unstable();
    accounted.sort_unstable();
    assert_eq!(accounted, expected, "not every original process was reaped");
}
