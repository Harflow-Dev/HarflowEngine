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

/// How the writer ended after its owner was killed.
#[derive(Debug, PartialEq, Eq)]
enum WriterEnd {
    /// It exited by itself, and cleanup found nothing to do.
    Clean,
    /// It stayed alive past the wait and was killed by its recorded identity.
    Retained,
}

/// Waits for the writer to exit. If it is still alive after the wait, `on_retained` runs
/// while it is alive (the status check); the writer is then killed by its recorded identity
/// and must be gone. Anything else (an exit that is not clean, a kill that fails) panics.
fn settle_writer(writer: &ProcessIdentity, on_retained: impl FnOnce()) -> WriterEnd {
    let end = Instant::now() + Duration::from_secs(5);
    let mut observation = support::observe(writer);
    while observation != IdentityObservation::Dead && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        observation = support::observe(writer);
    }
    if observation == IdentityObservation::Dead {
        let report = cleanup(std::slice::from_ref(writer), Duration::ZERO);
        assert_eq!(
            report.exited,
            [writer.pid()],
            "writer did not exit cleanly after owner EOF; cleanup={report:?}"
        );
        assert!(
            report.killed.is_empty() && report.kept.is_empty(),
            "writer required cleanup after the clean boundary: {report:?}"
        );
        return WriterEnd::Clean;
    }
    on_retained();
    let report = cleanup(std::slice::from_ref(writer), Duration::ZERO);
    assert_eq!(
        report.killed,
        [writer.pid()],
        "the retained writer was not killed by identity: {report:?}"
    );
    assert!(report.kept.is_empty(), "unaccounted writer: {report:?}");
    assert!(!alive(writer), "the retained writer survived its kill");
    WriterEnd::Retained
}

/// Events the scripted task commits before it reaches its gate: `task_started` (the init
/// line) and the two `assistant_text` events of `start_held`'s script.
const AGENT_LINES: usize = 3;

/// Waits until `task-events` shows every agent stdout line committed. The owner is killed
/// only after that, so the writer is idle when it loses its owner.
fn wait_for_agent_lines(scratch: &Scratch, task: &str) {
    owner_support::wait_for(
        "agent stdout events committed",
        Duration::from_secs(15),
        || {
            let (code, stdout, _) =
                ctl(scratch, "", &["task-events", task, "--all-kinds", "--json"]);
            // `"seq"` is the key of an event; `first_seq`, `last_seq` and `final_seq` do not match.
            (code == Some(0) && stdout.matches("\"seq\"").count() >= AGENT_LINES).then_some(())
        },
    );
}

/// Owner death with the writer idle. Exactly one outcome is accepted:
///
/// (a) the writer exits by itself (the healthy EOF boundary); or
/// (b) the writer stays alive, the documented owner-loss retention. Then `status` must report
///     `output_capture: lost_with_owner`, and the writer is killed by its recorded identity.
///
/// Anything else fails: a writer exit that is not clean, another capture state while the
/// writer is retained, or an unaccounted process (`release_and_verify` covers every recorded
/// process). `docs/task-runtime-core.md` limits the no-surviving-writer claim to the healthy
/// EOF boundary, so (b) is allowed under load. Telling a mid-exchange retention (`ack_send`,
/// `owner_lost_buffered`, `partial_frame`) from a quiet-boundary defect needs a writer-side
/// cause file: the writer's `harflow-writer-cause:` line goes to a stderr pipe owned by the
/// killed owner, and `Scratch::err()` is the fake agent's stderr. That is the tracked
/// owner/writer protocol follow-up. The owner is killed only after every agent line is
/// committed, which keeps (b) rare.
#[test]
fn owner_death_at_a_quiet_boundary_leaves_no_writer_survivor() {
    let scratch = Scratch::new_at("writer-loss", Path::new("/tmp"));
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let (task, owner, agent) = start_held(&scratch, &mut guard);
    let writer = writer_identity(&guard, &owner, &agent);
    wait_for_agent_lines(&scratch, &task);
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
    let end = settle_writer(&writer, || {
        let retained = status(&scratch, &task);
        assert_eq!(
            field(field(&retained, "task"), "output_capture").as_str(),
            Some("lost_with_owner"),
            "a retained writer needs the documented owner-loss status"
        );
    });
    eprintln!("writer-owner-loss outcome: {end:?}");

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
