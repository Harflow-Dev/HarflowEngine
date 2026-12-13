#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Public status projection against a real, gated fake-agent descendant.
#[path = "run_real_process/mod.rs"]
mod support;

use hf_application::process::IdentityPort;
use hf_domain::{
    process::{IdentityObservation, ProcessIdentity},
    workflow::json::Json,
};
use hf_platform::{
    process::{MacIdentity, observed_executable_path},
    task_runtime::caller::observe_caller,
};
use hf_storage::{Limits, Store};
use std::{
    fs,
    io::Write,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    time::{Duration, Instant},
};
use support::retry::retry_busy;
use support::{Guard, Scratch, alive, cleanup, ctl, run_args};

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

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key} in {value:?}"))
}

fn status(scratch: &Scratch, task: &str) -> Json {
    let (code, stdout, stderr) = ctl(scratch, "", &["status", task, "--json"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let parsed = hf_interfaces::workflow::json_text::parse(&stdout).unwrap();
    field(&parsed, "task").clone()
}

fn items(task: &Json) -> &[Json] {
    task.as_object()
        .and_then(|task| task.get("survivors"))
        .and_then(|report| report.as_object())
        .and_then(|report| report.get("items"))
        .and_then(Json::as_array)
        .map_or(&[], Vec::as_slice)
}

fn same_identity(json: &Json, expected: &ProcessIdentity) -> bool {
    let int_matches = |key: &str, value: u64| {
        field(json, key)
            .as_int()
            .is_some_and(|found| found.text() == value.to_string())
    };
    field(json, "pid")
        .as_int()
        .is_some_and(|found| found.text() == expected.pid().to_string())
        && int_matches("start_seconds", expected.start_seconds())
        && int_matches("start_microseconds", expected.start_microseconds())
        && field(json, "boot_uuid").as_str() == Some(expected.boot_uuid())
}

fn assert_survivor(task: &Json, identity: &ProcessIdentity, state: &str) {
    let row = items(task)
        .iter()
        .find(|row| same_identity(field(row, "identity"), identity))
        .unwrap_or_else(|| panic!("identity {identity:?} absent from survivors: {task:?}"));
    assert_eq!(field(row, "state").as_str(), Some(state), "{row:?}");
}

fn task_id(stdout: &str) -> String {
    stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("ctl run omitted task id: {stdout}"))
        .to_owned()
}

fn retained(root: &Path) -> Vec<ProcessIdentity> {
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

fn identify(
    scratch: &Scratch,
    processes: &[ProcessIdentity],
) -> (ProcessIdentity, ProcessIdentity) {
    let shim = scratch.bin.join("claude").display().to_string();
    let agents: Vec<_> = processes
        .iter()
        .filter(|identity| {
            std::process::Command::new("/bin/ps")
                .args(["-o", "command=", "-p", &identity.pid().to_string()])
                .output()
                .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(&shim))
        })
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
    let executable = observed_executable_path(&owner, deadline()).unwrap();
    assert!(processes.contains(&owner));
    assert_eq!(
        fs::canonicalize(executable).ok(),
        fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).ok()
    );
    (owner, agent)
}

fn writer(owner: &ProcessIdentity, agent: &ProcessIdentity) -> ProcessIdentity {
    let ctl_path = fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).unwrap();
    wait_for("ctl writer identity", Duration::from_secs(15), || {
        let output = std::process::Command::new("/bin/ps")
            .args(["-ax", "-o", "pid=,ppid="])
            .output()
            .ok()?;
        String::from_utf8(output.stdout)
            .ok()?
            .lines()
            .find_map(|line| {
                let mut fields = line
                    .split_whitespace()
                    .map(|field| field.parse::<u32>().unwrap_or(0));
                let (pid, parent) = (fields.next()?, fields.next()?);
                if parent != owner.pid() || pid == agent.pid() {
                    return None;
                }
                let seen = observe_caller(pid, deadline()).ok()?;
                let me = &seen.chain.first()?.identity;
                let up = &seen.chain.get(1)?.identity;
                let executable = observed_executable_path(me, deadline()).ok()?;
                (up == owner && fs::canonicalize(executable).ok()? == ctl_path).then(|| me.clone())
            })
    })
}

fn parent_pid(identity: &ProcessIdentity) -> Option<u32> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &identity.pid().to_string()])
        .output()
        .ok()?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

struct DescendantGate<'a> {
    listener: &'a UnixListener,
    connection: Option<UnixStream>,
    identity: Option<ProcessIdentity>,
}

impl DescendantGate<'_> {
    fn accept(&mut self) {
        let stream = wait_for("descendant gate", Duration::from_secs(10), || {
            self.listener.accept().ok().map(|(stream, _)| stream)
        });
        let _ = stream.set_nonblocking(false);
        self.connection = Some(stream);
    }

    fn release(&mut self) {
        if let Some(stream) = &mut self.connection {
            let _ = stream.write_all(b"1");
        }
    }
}

impl Drop for DescendantGate<'_> {
    fn drop(&mut self) {
        self.release();
        if let Some(identity) = &self.identity {
            let report = cleanup(std::slice::from_ref(identity), Duration::from_secs(2));
            if !report.kept.is_empty() {
                eprintln!("descendant cleanup could not account for process: {report:?}");
            }
        }
    }
}

fn redirect_descendant_streams(scratch: &Scratch) {
    let shim = scratch.bin.join("claude");
    let source = fs::read_to_string(&shim).unwrap();
    let source = source.replace(
        "stdout=None,\n                stderr=None,",
        "stdout=subprocess.DEVNULL,\n                stderr=subprocess.DEVNULL,",
    );
    fs::write(&shim, source).unwrap();
}

#[test]
fn status_tracks_same_descendant_identity_across_agent_exit_then_unknown_after_exit() {
    let scratch = Scratch::new("survivor-status");
    // Keep the detached test child from retaining the agent's output pipes.
    redirect_descendant_streams(&scratch);

    let agent_gate = scratch.gate("a");
    let descendant_listener = scratch.gate("desc");
    let mut guard = Guard::new(&scratch, &agent_gate);
    let mut descendant = DescendantGate {
        listener: &descendant_listener,
        connection: None,
        identity: None,
    };
    let (code, stdout, stderr) = ctl(
        &scratch,
        "read,init,descendant,gate:a,result,eofwait,exit:0",
        &run_args(&scratch, "Run the scripted task."),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let task = task_id(&stdout);

    let child = wait_for("recorded gated child", Duration::from_secs(10), || {
        let text = fs::read_to_string(scratch.dir.join("desc.pid")).ok()?;
        let pid = text.trim().parse::<u32>().ok()?;
        MacIdentity.identity(pid)
    });
    descendant.identity = Some(child.clone());
    descendant.accept();
    assert!(alive(&child), "child must remain alive at its gate");

    let processes = wait_for("retained owner and agent", Duration::from_secs(15), || {
        let found = retained(&scratch.root);
        (found.len() == 2).then_some(found)
    });
    processes
        .iter()
        .cloned()
        .for_each(|identity| guard.observe(identity));
    let (owner, agent) = identify(&scratch, &processes);
    guard.observe(writer(&owner, &agent));
    guard.unidentified = false;

    wait_for(
        "live descendant status row",
        Duration::from_secs(15),
        || {
            let doc = status(&scratch, &task);
            items(&doc)
                .iter()
                .any(|row| same_identity(field(row, "identity"), &child))
                .then_some(doc)
        },
    );
    assert_survivor(&status(&scratch, &task), &child, "alive");
    assert!(alive(&child), "status must not signal the descendant");

    guard.release_gate();
    wait_for(
        "agent exit and child reparenting",
        Duration::from_secs(30),
        || {
            (!alive(&agent)
                && alive(&child)
                && parent_pid(&child).is_some_and(|parent| parent != agent.pid()))
            .then_some(())
        },
    );
    let after_agent = status(&scratch, &task);
    assert_survivor(&after_agent, &child, "alive");
    assert!(
        alive(&child),
        "the original process identity remains alive after reparenting"
    );

    descendant.release();
    wait_for("child exit", Duration::from_secs(10), || {
        (support::observe(&child) == IdentityObservation::Dead).then_some(())
    });
    let after_child = status(&scratch, &task);
    assert_survivor(&after_child, &child, "unknown");

    wait_for("terminal task", Duration::from_secs(20), || {
        (field(&status(&scratch, &task), "status").as_str() == Some("completed")).then_some(())
    });
    let cleaned = guard.finish(Duration::from_secs(10));
    assert!(
        cleaned.killed.is_empty() && cleaned.kept.is_empty(),
        "{cleaned:?}"
    );
}
