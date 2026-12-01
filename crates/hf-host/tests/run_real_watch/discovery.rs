//! Deadline-bounded discovery for the ordinary scratch launch.
use super::{Budget, observer};
use crate::support::{Guard, Scratch, alive};
use hf_domain::process::ProcessIdentity;
use hf_platform::{process::observed_executable_path, task_runtime::caller::observe_caller};
use hf_storage::{Limits, Store};
use std::{fs, os::unix::net::UnixListener, time::Duration};

pub fn held(scratch: &Scratch, guard: &mut Guard<'_>, gate: &UnixListener, budget: &Budget) {
    let end = budget.end(Duration::from_secs(15));
    let processes = loop {
        budget.check();
        let found = Store::open_with(
            &scratch.root,
            Limits::default(),
            end,
            hf_platform::lease::shared(),
            hf_host::task_runtime::store_options::suppressed(),
        )
        .unwrap_or_else(|error| {
            budget.check();
            panic!("C5 retained store open: {error:?}")
        })
        .retained_runtime_processes(8, end)
        .unwrap_or_else(|error| {
            budget.check();
            panic!("C5 retained identities: {error:?}")
        });
        budget.check();
        if found.len() == 2 {
            break found;
        }
        budget.wait(end, "retained owner and agent", Duration::from_millis(25));
    };
    for process in &processes {
        guard.observe(process.clone());
    }
    let (owner, agent) = identify(scratch, &processes, budget);
    guard.observe(writer(scratch, &owner, &agent, budget));
    guard.unidentified = false;
    let end = budget.end(Duration::from_secs(10));
    while guard.connection.is_none() {
        if let Ok((stream, _)) = gate.accept() {
            stream.set_nonblocking(false).unwrap();
            guard.connection = Some(stream);
            break;
        }
        budget.wait(end, "initial agent gate", Duration::from_millis(20));
    }
    budget.check();
    assert!(guard.recorded().iter().all(alive));
    budget.check();
}

fn identify(
    scratch: &Scratch,
    processes: &[ProcessIdentity],
    budget: &Budget,
) -> (ProcessIdentity, ProcessIdentity) {
    let shim = scratch.bin.join("claude").display().to_string();
    let agents: Vec<_> = processes
        .iter()
        .filter(|process| {
            let pid = process.pid().to_string();
            observer::ps(
                scratch,
                &["-o", "command=", "-p", &pid],
                budget.end(Duration::from_secs(3)),
                budget,
            )
            .contains(&shim)
        })
        .collect();
    assert_eq!(
        agents.len(),
        1,
        "inconclusive agent identity: {processes:?}"
    );
    let agent = agents[0].clone();
    let seen = observe_caller(agent.pid(), budget.end(Duration::from_secs(10)));
    budget.check();
    let owner = seen
        .ok()
        .and_then(|seen| seen.chain.get(1).map(|link| link.identity.clone()))
        .expect("inconclusive owner identity");
    assert!(processes.contains(&owner));
    assert!(
        matches_executable(&owner, budget.end(Duration::from_secs(10)), budget),
        "owner executable mismatch"
    );
    (owner, agent)
}
fn matches_executable(
    identity: &ProcessIdentity,
    end: std::time::Instant,
    budget: &Budget,
) -> bool {
    let executable = observed_executable_path(identity, end);
    budget.check();
    match (
        executable.ok().and_then(|path| fs::canonicalize(path).ok()),
        fs::canonicalize(env!("CARGO_BIN_EXE_harflow-ctl")).ok(),
    ) {
        (Some(actual), Some(expected)) => actual == expected,
        _ => false,
    }
}
fn writer(
    scratch: &Scratch,
    owner: &ProcessIdentity,
    agent: &ProcessIdentity,
    budget: &Budget,
) -> ProcessIdentity {
    let end = budget.end(Duration::from_secs(15));
    loop {
        let text = observer::ps(scratch, &["-ax", "-o", "pid=,ppid="], end, budget);
        for line in text.lines() {
            let mut fields = line
                .split_whitespace()
                .map(|field| field.parse::<u32>().unwrap_or(0));
            let (Some(pid), Some(parent)) = (fields.next(), fields.next()) else {
                continue;
            };
            if parent != owner.pid() || pid == agent.pid() {
                continue;
            }
            let seen = observe_caller(pid, end);
            budget.check();
            if let Ok(seen) = seen
                && let (Some(me), Some(up)) = (seen.chain.first(), seen.chain.get(1))
                && &up.identity == owner
                && matches_executable(&me.identity, end, budget)
            {
                return me.identity.clone();
            }
        }
        budget.wait(end, "ctl writer identity", Duration::from_millis(25));
    }
}
