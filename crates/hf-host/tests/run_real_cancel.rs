#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Public ctl cancellation and resume refusals against a local gated fake process.
#[path = "run_real_process/mod.rs"]
mod support;

use hf_domain::process::ProcessIdentity;
use hf_platform::{process::observed_executable_path, task_runtime::caller::observe_caller};
use hf_storage::{Limits, Store};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use support::{Guard, Scratch, alive, ctl, run_args};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn wait_for<T>(what: &str, within: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + within;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Retries only `Busy` (the detached owner can still hold the store) with a short backoff.
/// One cutoff is fixed before the first attempt; no attempt or storage call starts or runs
/// past it, and once it has passed the last original error fails the test.
fn retry_busy<T>(mut attempt: impl FnMut(Instant) -> hf_storage::Result<T>) -> T {
    let cutoff = Instant::now() + Duration::from_secs(5);
    loop {
        match attempt(cutoff) {
            Ok(value) => return value,
            Err(hf_storage::Error::Busy) if Instant::now() < cutoff => {
                std::thread::sleep(Duration::from_millis(40));
                // The sleep may cross the cutoff: no attempt starts after it.
                assert!(
                    Instant::now() < cutoff,
                    "store read failed: {:?}",
                    hf_storage::Error::Busy
                );
            }
            Err(error) => panic!("store read failed: {error:?}"),
        }
    }
}

fn recorded(root: &Path) -> Vec<ProcessIdentity> {
    retry_busy(|cutoff| {
        Store::open_with(
            root,
            Limits::default(),
            cutoff,
            hf_platform::lease::shared(),
            hf_host::task_runtime::store_options::suppressed(),
        )?
        .retained_runtime_processes(8, cutoff)
    })
}

fn command(pid: u32) -> String {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn identify(
    scratch: &Scratch,
    processes: &[ProcessIdentity],
) -> (ProcessIdentity, ProcessIdentity) {
    let shim = scratch.bin.join("claude").display().to_string();
    let agents: Vec<_> = processes
        .iter()
        .filter(|process| command(process.pid()).contains(&shim))
        .collect();
    assert_eq!(
        agents.len(),
        1,
        "inconclusive agent identity: {processes:?}"
    );
    let agent = agents[0].clone();
    let owner = observe_caller(agent.pid(), deadline())
        .ok()
        .and_then(|seen| seen.chain.get(1).map(|link| link.identity.clone()))
        .expect("inconclusive owner identity");
    let ctl = fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).unwrap();
    let executable = observed_executable_path(&owner, deadline()).unwrap();
    assert!(processes.contains(&owner));
    assert_eq!(fs::canonicalize(executable).ok(), Some(ctl));
    (owner, agent)
}

fn task_id(stdout: &str) -> String {
    stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|part| part.split('"').next())
        .unwrap_or_else(|| panic!("ctl run omitted task id: {stdout}"))
        .to_owned()
}

fn finish_and_check(scratch: &Scratch, guard: &mut Guard<'_>, task: &str, status: &str) {
    if status != "cancelled" {
        guard.release_gate();
    }
    let (_, body, error) = wait_for("terminal task status", Duration::from_secs(30), || {
        let result = ctl(scratch, "", &["status", task, "--json"]);
        (result.0 == Some(0) && result.1.contains(&format!("\"status\": \"{status}\"")))
            .then_some(result)
    });
    assert!(
        body.contains(&format!("\"status\": \"{status}\"")),
        "{body}{error}"
    );
    let report = guard.finish(Duration::from_secs(10));
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.exited.len(), 3);
}

fn marked_ctl(scratch: &Scratch, command: &str, task: &str) -> (Option<i32>, String, String) {
    let output = scratch.dir.join("marked.out");
    let error = scratch.dir.join("marked.err");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args([command, task, "--json"])
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", scratch.bin.display()))
        .env("HOME", &scratch.dir)
        .env("HARFLOW_STATE_ROOT", &scratch.root)
        .env("HARFLOW_TASK_ID", "caller-marker")
        .current_dir(&scratch.dir)
        .stdin(std::process::Stdio::null())
        .stdout(fs::File::create(&output).unwrap())
        .stderr(fs::File::create(&error).unwrap())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("marked cancel command timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (
        code,
        fs::read_to_string(output).unwrap_or_default(),
        fs::read_to_string(error).unwrap_or_default(),
    )
}

fn with_held<T>(
    name: &str,
    steps: &str,
    run: impl FnOnce(&Scratch, &mut Guard<'_>, String) -> T,
) -> T {
    let scratch = Scratch::new(name);
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let (code, stdout, stderr) = ctl(
        &scratch,
        steps,
        &run_args(&scratch, "Run the scripted task."),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let task = task_id(&stdout);
    let processes = wait_for(
        "retained owner and fake agent",
        Duration::from_secs(15),
        || {
            let found = recorded(&scratch.root);
            (found.len() == 2).then_some(found)
        },
    );
    processes
        .iter()
        .cloned()
        .for_each(|process| guard.observe(process));
    let (owner, agent) = identify(&scratch, &processes);
    let writer = wait_for("ctl writer", Duration::from_secs(15), || {
        let output = std::process::Command::new("/bin/ps")
            .args(["-ax", "-o", "pid=,ppid="])
            .output()
            .ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        text.lines().find_map(|line| {
            let mut fields = line
                .split_whitespace()
                .map(|field| field.parse::<u32>().unwrap_or(0));
            let (pid, parent) = (fields.next()?, fields.next()?);
            if parent != owner.pid() || pid == agent.pid() {
                return None;
            }
            let observed = observe_caller(pid, deadline()).ok()?;
            let me = &observed.chain.first()?.identity;
            let up = &observed.chain.get(1)?.identity;
            let executable = observed_executable_path(me, deadline()).ok()?;
            (up == &owner
                && fs::canonicalize(executable).ok()?
                    == fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).ok()?)
            .then(|| me.clone())
        })
    });
    guard.observe(writer);
    guard.unidentified = false;
    assert!(guard.recorded().iter().all(alive));
    run(&scratch, &mut guard, task)
}

#[test]
fn cancel_running_task_is_durable_and_settles_from_its_original_owner() {
    with_held(
        "cancel-running",
        "read,init,gate:a,result,eofwait,exit:0",
        |scratch, guard, task| {
            let (code, reply, stderr) = ctl(scratch, "", &["cancel", &task, "--json"]);
            assert_eq!(code, Some(0), "{reply}{stderr}");
            assert!(reply.contains("\"state\": \"requested\""), "{reply}");
            assert!(
                reply.contains(&format!("\"task_id\": \"{task}\"")),
                "{reply}"
            );
            let (replay_code, replay, replay_error) =
                ctl(scratch, "", &["cancel", &task, "--json"]);
            assert_eq!(replay_code, Some(0), "{replay}{replay_error}");
            assert!(
                replay.contains("\"state\": \"already_requested\"")
                    || replay.contains("\"state\": \"recorded\""),
                "{replay}"
            );
            assert!(replay.contains(&format!("\"task_id\": \"{task}\"")));
            let (status_code, status, status_err) =
                wait_for("cancelled task status", Duration::from_secs(30), || {
                    let result = ctl(scratch, "", &["status", &task, "--json"]);
                    (result.0 == Some(0) && result.1.contains("\"status\": \"cancelled\""))
                        .then_some(result)
                });
            assert_eq!(status_code, Some(0), "{status}{status_err}");
            assert!(status.contains("\"exit_code\": -15"), "{status}");
            assert!(status.contains("\"output_drained\": true"), "{status}");
            assert!(status.contains("\"state\": \"recorded\""), "{status}");
            let (retry_code, retry, retry_error) = ctl(scratch, "", &["cancel", &task, "--json"]);
            assert_eq!(retry_code, Some(0), "{retry}{retry_error}");
            assert!(retry.contains("\"state\": \"recorded\""), "{retry}");
            let (event_code, events, event_error) = ctl(
                scratch,
                "",
                &["task-events", "--all-kinds", &task, "--json"],
            );
            assert_eq!(event_code, Some(0), "{events}{event_error}");
            assert!(events.contains("task_finished"), "{events}");
            let report = guard.finish(Duration::from_secs(10));
            assert!(
                report.killed.is_empty() && report.kept.is_empty(),
                "{report:?}"
            );
            assert_eq!(report.exited.len(), 3);
        },
    )
}

#[test]
fn cancel_prefix_resolves_and_caller_refusal_precedes_task_lookup() {
    with_held(
        "cancel-prefix-caller",
        "read,init,gate:a,result,eofwait,exit:0",
        |scratch, guard, task| {
            let (short_code, short, short_error) = ctl(scratch, "", &["cancel", "a", "--json"]);
            assert_eq!(short_code, Some(1), "{short}{short_error}");
            assert!(
                short.contains("ambiguous_task_id") || short.contains("prefix_too_short"),
                "{short}"
            );
            let prefix = &task[..8];
            let (code, reply, error) = ctl(scratch, "", &["cancel", prefix, "--json"]);
            assert_eq!(code, Some(0), "{reply}{error}");
            assert!(
                reply.contains(&format!("\"input\": \"{prefix}\"")),
                "{reply}"
            );
            assert!(
                reply.contains(&format!("\"task_id\": \"{task}\"")),
                "{reply}"
            );

            let (known_code, known, known_error) = marked_ctl(scratch, "cancel", &task);
            let (unknown_code, unknown, unknown_error) =
                marked_ctl(scratch, "cancel", "not-a-task");
            assert_eq!((known_code, unknown_code), (Some(1), Some(1)));
            assert_eq!(known, unknown, "caller refusal must precede lookup");
            assert_eq!(
                known_error, unknown_error,
                "stderr refusal bytes must match"
            );
            assert!(known.contains("invalid_params"), "{known}{known_error}");
            let resume_known = marked_ctl(scratch, "resume", &task);
            let resume_unknown = marked_ctl(scratch, "resume", "not-a-task");
            let refusal = "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
            assert_eq!(resume_known.0, Some(1));
            assert_eq!(resume_unknown.0, Some(1));
            assert_eq!(resume_known.1, resume_unknown.1);
            assert_eq!(resume_known.2, resume_unknown.2);
            assert_eq!(known_error, format!("harflow-ctl: error: {refusal}\n"));
            assert_eq!(resume_known.2, known_error);
            assert!(known.contains(refusal), "{known}");
            assert!(resume_known.1.contains("nested_dispatch_refused"));

            let (missing_code, _, missing_error) = ctl(scratch, "", &["cancel", "--json"]);
            assert_eq!(missing_code, Some(2));
            assert!(missing_error.contains("required"), "{missing_error}");
            finish_and_check(scratch, guard, &task, "cancelled");
        },
    )
}

#[test]
fn unknown_cancel_on_a_missing_root_does_not_create_it() {
    let scratch = Scratch::new("cancel-unknown-root");
    let (code, output, error) = ctl(
        &scratch,
        "",
        &["cancel", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--json"],
    );
    assert_eq!(code, Some(1), "{output}{error}");
    assert!(output.contains("unknown_task"), "{output}");
    assert!(
        !scratch.root.exists(),
        "unknown cancel must not create a root"
    );
}

#[test]
fn running_resume_refuses_without_starting_another_fake_process() {
    with_held(
        "resume-running",
        "read,init,gate:a,result,eofwait,exit:0",
        |scratch, guard, task| {
            let log = scratch.dir.join("starts.log");
            let before = wait_for("fake start marker", Duration::from_secs(10), || {
                fs::read(&log).ok().filter(|bytes| bytes.contains(&b'\n'))
            });
            let (code, output, error) = ctl(scratch, "", &["resume", &task, "--json"]);
            assert_eq!(code, Some(1), "{output}{error}");
            assert!(output.contains("invalid_params"), "{output}");
            assert!(output.contains("still running"), "{output}");
            assert_eq!(fs::read(&log).unwrap(), before);
            finish_and_check(scratch, guard, &task, "completed");
        },
    )
}

#[test]
fn terminal_cancel_is_success_without_creating_a_new_intent() {
    with_held(
        "cancel-terminal",
        "read,init,gate:a,result,eofwait,exit:0",
        |scratch, guard, task| {
            finish_and_check(scratch, guard, &task, "completed");
            let (code, output, error) = ctl(scratch, "", &["cancel", &task, "--json"]);
            assert_eq!(code, Some(0), "{output}{error}");
            assert!(output.contains("\"status\": \"completed\""), "{output}");
            assert!(!output.contains("cancel_intent"), "{output}");
        },
    )
}
