//! A descendant that keeps the agent's pipes open and a recorded descendant that outlives the
//! terminal, with the real discovery, sampler and stored binding.
use super::{
    driver::Driver,
    harness::{Ctx, Script, WriterConfig, start_owner, with_case},
    owner_cases::{exited, wait_for},
    serial_case,
    survivor_rig::{live_report, micros_now, reasons, strings},
};
use crate::task_runtime::owner_runtime::Runtime;
use hf_application::process::IdentityPort as _;
use hf_domain::{
    process::{ProcessExit, ProcessIdentity},
    survivor::{SurvivorAttribution, SurvivorSample},
    task_runtime::{CaptureLoss, WriterOperation},
};
use hf_interfaces::survivor::{Report, extend_archive};
use hf_platform::process::MacIdentity;
use std::{
    process::{Child, Command, Stdio},
    rc::Rc,
    time::Duration,
};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;

/// The reasons without `collection_incomplete`, which follows the table helper's 25 ms budget
/// and so depends on machine load, not on what the case exercises.
fn without_budget_flag(report: &Report) -> Vec<String> {
    let mut found = reasons(report);
    found.retain(|reason| reason != "collection_incomplete");
    found
}

fn alive_item(report: &Report, identity: &ProcessIdentity) -> bool {
    report["items"].as_array().unwrap().iter().any(|item| {
        item["identity"]["pid"].as_u64() == Some(u64::from(identity.pid()))
            && item["state"] == "alive"
    })
}

/// In a fresh-process case the scripted agent watches its parent, and so would a descendant
/// of the agent (whose parent is the agent, not the test): that descendant must outlive it.
/// This edits only the case's own installed copy of the script.
pub(super) fn let_descendants_outlive_the_agent(ctx: &Ctx) {
    let shim = ctx.fake.bin.join("claude");
    let source = std::fs::read_to_string(&shim).unwrap().replace(
        "if os.environ.get(\"FAKE_PARENT_PID\"):",
        "if os.environ.get(\"FAKE_PARENT_PID\") and \"--descendant\" not in sys.argv:",
    );
    std::fs::write(&shim, source).unwrap();
}

fn tick_until(runtime: &mut Runtime, what: &str, mut done: impl FnMut() -> bool) {
    wait_for(what, Duration::from_secs(20), || {
        assert!(
            !runtime.tick().unwrap(),
            "no terminal while waiting for {what}"
        );
        done()
    });
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pipe_holding_descendant_is_reported_running_then_terminates_with_the_marker() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_pipe_cases::pipe_holding_descendant_is_reported_running_then_terminates_with_the_marker",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-pipe-holder");
    let_descendants_outlive_the_agent(&ctx);
    let seed = ctx.seed("read,init,descendant,gate:a,text,result,exit:0", VERSION);
    let script = Rc::new(Script::default());
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let probe = seed.probe.clone();
    let (descendant, reply) = with_case(&ctx, case, |case| {
        let runtime = &mut case.runtime;
        runtime.initialize().expect("owner start");
        wait_for("descendant pid", Duration::from_secs(20), || {
            ctx.fake.descendant_pid().is_some()
        });
        let pid = ctx.fake.descendant_pid().unwrap();
        let identity = MacIdentity.identity(pid).expect("descendant identity");
        assert!(
            ctx.cleanup
                .gates
                .borrow_mut()
                .connect("desc", Duration::from_secs(20))
        );

        // The agent's exit is gated until the probe appears in status.
        let mut seen = None;
        tick_until(runtime, "the descendant in status", || {
            seen = live_report(&probe, false);
            seen.as_ref()
                .is_some_and(|report| alive_item(report, &identity))
        });
        let before_exit = seen.unwrap();
        assert_eq!(before_exit["state"], "present");
        assert_eq!(
            without_budget_flag(&before_exit),
            strings(&["sampling_interval"])
        );
        assert!(before_exit["final_scan"].is_null());

        ctx.cleanup.gates.borrow_mut().open("a");
        wait_for("agent exit", Duration::from_secs(20), || exited(runtime));
        for _ in 0..200 {
            assert!(
                !runtime.tick().unwrap(),
                "no terminal while the pipe is held"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(seed.task_status().as_deref(), Some("running"));
        let held = live_report(&probe, false).unwrap();
        assert_eq!(
            held["state"], "present",
            "the probe is still alive and attributed"
        );
        assert!(alive_item(&held, &identity));
        assert!(
            held["final_scan"].is_null(),
            "no marker before the terminal publication"
        );
        assert_eq!(without_budget_flag(&held), strings(&["sampling_interval"]));

        ctx.cleanup.gates.borrow_mut().close("desc");
        wait_for("settlement", Duration::from_secs(20), || {
            runtime.tick().unwrap()
        });
        runtime.settle_writer().unwrap();
        identity
    });
    drop(reply);
    // The descendant left cooperatively when its gate closed; a leftover fails the test and is
    // never signalled.
    wait_for("descendant exit", Duration::from_secs(5), || {
        MacIdentity.identity(descendant.pid()).as_ref() != Some(&descendant)
    });
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    let finished = live_report(&probe, true).unwrap();
    assert!(finished["final_scan"].is_object());
    assert!(reasons(&finished).contains(&"root_exited_unattributable".to_owned()));
    assert!(!reasons(&finished).contains(&"final_scan_not_recorded".to_owned()));
    assert_eq!(finished["items"].as_array().unwrap().len(), 1);
    assert_ne!(finished["items"][0]["state"], "alive", "the probe exited");
    seed.assert_never_accepted();
}

/// A process this test starts: `cat` exits when its stdin closes, so release is cooperative.
/// Nothing is ever signalled; a leftover is reported.
struct Leaf(Child);
impl Leaf {
    fn release(&mut self) {
        drop(self.0.stdin.take());
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while self.0.try_wait().ok().flatten().is_none() {
            if std::time::Instant::now() >= end {
                eprintln!("leaf {} did not exit after its input closed", self.0.id());
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Leaf {
    fn drop(&mut self) {
        self.release();
    }
}

fn attribution(root: &ProcessIdentity, leaf: &ProcessIdentity) -> SurvivorAttribution {
    let now = micros_now();
    let sample = |identity: &ProcessIdentity, ppid, at| SurvivorSample {
        identity: identity.clone(),
        ppid,
        zombie: false,
        at,
    };
    SurvivorAttribution {
        name: "cat".into(),
        before: vec![
            sample(leaf, root.pid(), now - 2_000),
            sample(root, 1, now - 1_990),
        ],
        after: vec![
            sample(leaf, root.pid(), now - 1_000),
            sample(root, 1, now - 990),
        ],
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn skipped_final_write_with_a_recorded_live_descendant_reports_it_present_but_unrecorded() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_pipe_cases::skipped_final_write_with_a_recorded_live_descendant_reports_it_present_but_unrecorded",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-r2-2");
    let seed = ctx.seed("read", VERSION);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let child = seed.evidence().ownership.child.clone().unwrap();
    let mut leaf = Leaf(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let identity = MacIdentity.identity(leaf.0.id()).expect("leaf identity");
    let attempt = seed.binding.attempt.as_str().to_owned();
    let archive = extend_archive(None, &child, &attempt, vec![attribution(&child, &identity)])
        .expect("archive");
    // The owner recorded the descendant while the child ran, then its final write was skipped:
    // the terminal is published without a marker.
    driver.command(WriterOperation::SurvivorEvidence(archive));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(driver.wait_finished(), ProcessExit::Code(0));
    // No result line was driven, so the task settles as failed: terminal all the same.
    assert_eq!(seed.task_status().as_deref(), Some("failed"));

    let report = live_report(&seed.probe, true).unwrap();
    assert_eq!(report["state"], "present");
    assert!(alive_item(&report, &identity));
    assert!(report["final_scan"].is_null());
    assert_eq!(
        reasons(&report),
        strings(&[
            "final_scan_not_recorded",
            "root_exited_unattributable",
            "sampling_interval"
        ])
    );
    leaf.release();
    assert!(
        leaf.0.try_wait().unwrap().is_some(),
        "the leaf exited on its own"
    );
    let gone = live_report(&seed.probe, true).unwrap();
    assert_eq!(gone["state"], "unknown");
    assert_eq!(gone["items"][0]["state"], "unknown");
}
