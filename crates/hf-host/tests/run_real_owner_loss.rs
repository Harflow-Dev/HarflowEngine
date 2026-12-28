#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "run_real_owner_loss/fingerprint.rs"]
mod fingerprint;
#[path = "run_real_owner_loss/support.rs"]
mod owner_support;
#[path = "run_real_process/mod.rs"]
mod support;

use hf_domain::process::ProcessIdentity;
use hf_domain::workflow::json::Json;
use hf_storage::{Limits, ReadSession};
use owner_support::{start_held, wait_for};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use support::{Guard, Scratch, alive, cleanup, ctl};

fn json(scratch: &Scratch, args: &[&str]) -> Json {
    let (code, stdout, stderr) = ctl(scratch, "", args);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    hf_interfaces::workflow::json_text::parse(&stdout).unwrap()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key} in {value:?}"))
}

fn task_doc(body: &Json, task: &str, path: &[&str]) -> Json {
    let mut value = body;
    for key in path {
        value = field(value, key);
    }
    value
        .as_array()
        .unwrap()
        .iter()
        .find(|row| field(row, "task_id").as_str() == Some(task))
        .unwrap_or_else(|| panic!("task {task} absent from {value:?}"))
        .clone()
}

fn assert_owner_lost(task_doc: &Json, task: &str) {
    assert_eq!(field(task_doc, "task_id").as_str(), Some(task));
    assert_eq!(field(task_doc, "status").as_str(), Some("running"));
    assert_eq!(field(task_doc, "exit_code"), &Json::Null);
    assert_eq!(field(task_doc, "output_drained").as_bool(), Some(false));
    assert_eq!(
        field(task_doc, "output_capture").as_str(),
        Some("lost_with_owner")
    );
    assert_eq!(
        field(task_doc, "input_channel").as_str(),
        Some("closed_with_owner")
    );
    let supervision = field(task_doc, "supervision");
    assert_eq!(field(supervision, "owner_state").as_str(), Some("dead"));
    assert_eq!(
        field(supervision, "capture_state").as_str(),
        Some("lost_with_owner")
    );
    assert_eq!(field(supervision, "process_state").as_str(), Some("alive"));
    assert_eq!(
        field(supervision, "live_input_state").as_str(),
        Some("closed_with_owner")
    );
}

fn status(scratch: &Scratch, task: &str) -> Json {
    json(scratch, &["status", task, "--json"])
        .as_object()
        .and_then(|object| object.get("task"))
        .unwrap()
        .clone()
}

fn assert_three_status_reads(scratch: &Scratch, task: &str, agent: &ProcessIdentity) {
    let first = wait_for("lost-owner projection", Duration::from_secs(10), || {
        let value = status(scratch, task);
        (field(&value, "output_capture").as_str() == Some("lost_with_owner")).then_some(value)
    });
    assert_owner_lost(&first, task);
    assert!(alive(agent), "fake agent must remain gated and alive");
    for _ in 1..3 {
        assert_owner_lost(&status(scratch, task), task);
        assert!(alive(agent), "fake agent must remain gated and alive");
    }
}

fn assert_list_and_page(scratch: &Scratch, task: &str) {
    let listing = json(scratch, &["list", "--json"]);
    assert_owner_lost(&task_doc(&listing, task, &["tasks"]), task);
    let page = json(scratch, &["task-list-page", "--limit", "10", "--json"]);
    assert_owner_lost(&task_doc(&page, task, &["result", "items"]), task);
}

fn event_page(scratch: &Scratch, task: &str, options: &[&str]) -> Json {
    let mut args = vec!["task-events", task];
    args.extend_from_slice(options);
    args.extend(["--all-kinds", "--json"]);
    json(scratch, &args)
        .as_object()
        .and_then(|object| object.get("result"))
        .unwrap()
        .clone()
}

struct DirectChild(std::process::Child);

impl Drop for DirectChild {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn refused_caller(scratch: &Scratch, task: &str) {
    let stdout = scratch.dir.join("marked.out");
    let stderr = scratch.dir.join("marked.err");
    let mut child = DirectChild(
        Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
            .args(["status", task, "--json"])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", scratch.bin.display()))
            .env("HOME", &scratch.dir)
            .env("HARFLOW_STATE_ROOT", &scratch.root)
            .env("HARFLOW_TASK_ID", "marked-caller")
            .current_dir(&scratch.dir)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(10);
    let code = loop {
        if let Some(result) = child.0.try_wait().unwrap() {
            break result.code();
        }
        if Instant::now() >= until {
            let _ = child.0.kill();
            let _ = child.0.wait();
            panic!("marked status timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code, Some(1));
    let body = fs::read_to_string(stdout).unwrap();
    assert!(body.contains("workflow_read_refused"), "{body}");
}

fn release_and_verify_cleanup(guard: &mut Guard<'_>) {
    guard.release_gate();
    let mut expected: Vec<_> = guard.recorded().iter().map(ProcessIdentity::pid).collect();
    let report = guard.finish(Duration::from_secs(4));
    assert!(
        report.kept.is_empty(),
        "unaccounted process survivors: {report:?}"
    );
    let mut accounted = report.exited;
    accounted.extend(report.killed);
    expected.sort_unstable();
    accounted.sort_unstable();
    assert_eq!(
        accounted, expected,
        "not every identity-guarded pid was reaped"
    );
}

fn assert_event_transition(scratch: &Scratch, task: &str, live_log: &Json) {
    let first_dead_log = event_page(scratch, task, &[]);
    let second_dead_log = event_page(scratch, task, &[]);
    for log in [&first_dead_log, &second_dead_log] {
        assert_eq!(
            field(field(log, "log"), "state").as_str(),
            Some("incomplete")
        );
        assert_eq!(
            field(field(log, "log"), "capture_state").as_str(),
            Some("lost_with_owner")
        );
    }
    assert_ne!(
        field(live_log, "change_token"),
        field(&first_dead_log, "change_token")
    );
    assert_eq!(
        field(&first_dead_log, "change_token"),
        field(&second_dead_log, "change_token")
    );
    let cursor = field(live_log, "newer_cursor").as_str().unwrap();
    let resumed = event_page(scratch, task, &["--cursor", cursor, "--limit", "1"]);
    assert_eq!(
        field(field(&resumed, "log"), "capture_state").as_str(),
        Some("lost_with_owner")
    );
    assert_eq!(
        field(&resumed, "change_token"),
        field(&first_dead_log, "change_token")
    );
}

fn assert_owner_loss_reads_are_read_only(
    session: &ReadSession,
    scratch: &Scratch,
    task: &str,
    agent: &ProcessIdentity,
    live_log: &Json,
) {
    session
        .snapshot(Instant::now() + Duration::from_secs(30), |_| {
            let priming = status(scratch, task);
            assert_owner_lost(&priming, task);
            assert!(
                alive(agent),
                "the gated fake remains alive during the pinned read"
            );
            let before = fingerprint::stable(&scratch.root);
            assert_three_status_reads(scratch, task, agent);
            assert_list_and_page(scratch, task);
            assert_event_transition(scratch, task, live_log);
            fingerprint::assert_unchanged(
                &before,
                &fingerprint::collect(&scratch.root),
                "read commands changed root bytes or mtimes",
            );
            assert!(
                alive(agent),
                "the fake remains gated through measured reads"
            );
            Ok(())
        })
        .unwrap();
}

/// The live owner may still record a changed process scan after the baseline, so a changed root is
/// measured again. A read that writes changes the root on every attempt and still fails.
fn live_read_without_writes(scratch: &Scratch, task: &str) -> Json {
    let mut changes = Vec::new();
    for _ in 0..5 {
        let before = fingerprint::stable(&scratch.root);
        let live_log = wait_for("two live capture events", Duration::from_secs(10), || {
            let page = event_page(scratch, task, &["--limit", "1", "--from", "oldest"]);
            (field(field(&page, "log"), "state").as_str() == Some("open")
                && field(&page, "newer_cursor").as_str().is_some())
            .then_some(page)
        });
        assert_eq!(
            field(field(&live_log, "log"), "state").as_str(),
            Some("open")
        );
        assert_eq!(
            field(field(&live_log, "log"), "capture_state").as_str(),
            Some("live")
        );
        changes = fingerprint::changes(&before, &fingerprint::collect(&scratch.root));
        if changes.is_empty() {
            return live_log;
        }
    }
    panic!("live read changed the state root: {changes:?}");
}

#[test]
fn owner_death_is_read_time_evidence_and_does_not_write_the_root() {
    let scratch = Scratch::new_at("owner-loss", Path::new("/tmp"));
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let (task, owner, agent) = start_held(&scratch, &mut guard);
    owner_support::wait_for_agent_lines(&scratch, &task);
    let read_session = ReadSession::open(
        &scratch.root,
        Limits::default(),
        Instant::now() + Duration::from_secs(10),
        hf_platform::lease::shared(),
    )
    .unwrap();
    read_session
        .snapshot(Instant::now() + Duration::from_secs(10), |_| Ok(()))
        .unwrap();
    let live_log = live_read_without_writes(&scratch, &task);
    assert!(alive(&owner) && alive(&agent));

    let killed = cleanup(std::slice::from_ref(&owner), Duration::ZERO);
    assert_eq!(
        killed.killed,
        [owner.pid()],
        "owner termination must be identity checked"
    );
    assert!(
        alive(&agent),
        "the gated fake agent must survive owner death"
    );
    assert_eq!(
        fs::read_to_string(scratch.dir.join("starts.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_owner_loss_reads_are_read_only(&read_session, &scratch, &task, &agent, &live_log);

    refused_caller(&scratch, &task);
    let missing = Scratch::new_at("owner-missing", Path::new("/tmp"));
    let (code, stdout, stderr) = ctl(&missing, "", &["status", &task, "--json"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("unknown_task"), "{stdout}");
    assert!(!missing.root.exists(), "missing-root read created state");

    drop(read_session);
    release_and_verify_cleanup(&mut guard);
}
