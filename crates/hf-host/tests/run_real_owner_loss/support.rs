use super::support::retry::retry_busy;
use super::support::{Guard, Scratch, alive, ctl, run_args};
use hf_domain::process::ProcessIdentity;
use hf_platform::{process::observed_executable_path, task_runtime::caller::observe_caller};
use hf_storage::{Limits, Store};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

pub fn wait_for<T>(what: &str, within: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + within;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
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

fn writer(owner: &ProcessIdentity, agent: &ProcessIdentity) -> ProcessIdentity {
    wait_for("ctl writer identity", Duration::from_secs(15), || {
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
            let seen = observe_caller(pid, deadline()).ok()?;
            let me = &seen.chain.first()?.identity;
            let up = &seen.chain.get(1)?.identity;
            let executable = observed_executable_path(me, deadline()).ok()?;
            (up == owner
                && fs::canonicalize(executable).ok()?
                    == fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).ok()?)
            .then(|| me.clone())
        })
    })
}

pub fn start_held(
    scratch: &Scratch,
    guard: &mut Guard<'_>,
) -> (String, ProcessIdentity, ProcessIdentity) {
    let (code, stdout, stderr) = ctl(
        scratch,
        "read,init,lines:2,gate:a,result,eofwait,exit:0",
        &run_args(scratch, "Run the scripted task."),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let task = stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|part| part.split('\"').next())
        .expect("ctl run omitted task id")
        .to_owned();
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
    let (owner, agent) = identify(scratch, &processes);
    guard.observe(writer(&owner, &agent));
    guard.unidentified = false;
    guard.await_gate(Duration::from_secs(10));
    assert!(guard.recorded().iter().all(alive));
    (task, owner, agent)
}
