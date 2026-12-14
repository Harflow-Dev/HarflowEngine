#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Report-only survivor containment against real descendants of a real fake agent.
//!
//! Probes are cooperative: each registers with this test's oracle socket and exits when the
//! oracle sends `exit` or closes the socket. Nothing here signals a probe. A probe that does
//! not exit within its bound is a test failure and is left for the owner to inspect.
#[path = "survivor_containment/probe_guard.rs"]
mod probe_guard;
#[path = "survivor_containment/probes.rs"]
mod probes;
#[path = "run_real_process/mod.rs"]
mod support;

use hf_application::process::IdentityPort;
use hf_domain::process::IdentityObservation;
use hf_platform::process::MacIdentity;
use probe_guard::ProbeGuard;
use probes::*;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};
use support::{Guard, observe};

const SETSID: &str = "read,init,setsid_descendant,gate:a,text,result,eofwait,exit:0";

#[test]
fn setsid_descendant_is_present_while_running_and_after_the_agent_exits() {
    let world = World::new("sv-setsid");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(SETSID, &oracle);
    guard.await_gate(Duration::from_secs(15));
    let registrations = oracle.wait_for(1);
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0].role, "setsid");
    let probe = probes.record(&registrations[0], false);
    // The probe leads its own session and group, apart from the agent's.
    let (agent, probe_group) = (registrations[0].ppid, ps_row(probe.pid()).unwrap().1);
    assert_ne!(ps_row(agent).unwrap().1, probe_group);

    let running = wait_for("the probe in status", Duration::from_secs(20), || {
        let task_json = status(scratch, &task);
        item_of(&task_json, &probe).is_some().then_some(task_json)
    });
    assert_eq!(text(field(&running, "status")), "running");
    let row = item_of(&running, &probe).unwrap();
    assert_eq!(text(field(row, "state")), "alive");
    assert_eq!(field(row, "chain").as_array().unwrap().len(), 2);
    let live = report(&running).unwrap();
    assert_eq!(text(field(live, "state")), "present");
    assert_contract(live, "running");

    guard.release_gate();
    let finished = world.wait_terminal(&task);
    let status_text = text(field(&finished, "status")).to_owned();
    let terminal = report(&finished).expect("terminal report");
    assert_contract(terminal, &status_text);
    assert_eq!(text(field(terminal, "state")), "present", "{terminal:?}");
    assert_eq!(
        text(field(item_of(&finished, &probe).unwrap(), "state")),
        "alive"
    );
    assert!(probes.alive().len() == 1, "the probe outlives the agent");
    assert!(
        reasons(terminal).contains(&"root_exited_unattributable".to_owned()),
        "{terminal:?}"
    );

    oracle.release_all();
    probes.finish(Duration::from_secs(10));
    let after = status(scratch, &task);
    assert_eq!(text(field(report(&after).unwrap(), "state")), "unknown");
    assert_contract(report(&after).unwrap(), &status_text);
    oracle.close();
    guard.disarm();
}

#[test]
fn same_group_descendant_shares_the_agents_group_and_is_present() {
    let world = World::new("sv-group");
    let (scratch, oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let desc_gate = scratch.gate("desc");
    let mut guard = Guard::new(scratch, &world.agent_gate);
    // The descendant must not keep the agent's pipes open.
    let shim = scratch.bin.join("claude");
    let source = fs::read_to_string(&shim).unwrap().replace(
        "stdout=None,\n                stderr=None,",
        "stdout=subprocess.DEVNULL,\n                stderr=subprocess.DEVNULL,",
    );
    fs::write(&shim, source).unwrap();
    let task = world.start(
        "read,init,descendant,gate:a,text,result,eofwait,exit:0",
        &oracle,
    );
    guard.await_gate(Duration::from_secs(15));
    let pid: u32 = wait_for("descendant pid", Duration::from_secs(10), || {
        fs::read_to_string(scratch.dir.join("desc.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    });
    let descendant = MacIdentity.identity(pid).expect("descendant identity");
    let (parent, group, _) = ps_row(pid).unwrap();
    assert_eq!(
        ps_row(parent).unwrap().1,
        group,
        "same process group as the agent"
    );
    let mut gate = wait_for("descendant at its gate", Duration::from_secs(10), || {
        desc_gate.accept().ok().map(|(s, _)| s)
    });
    let running = wait_for("the descendant in status", Duration::from_secs(20), || {
        let json = status(scratch, &task);
        item_of(&json, &descendant).is_some().then_some(json)
    });
    assert_eq!(
        text(field(item_of(&running, &descendant).unwrap(), "state")),
        "alive"
    );
    assert_contract(report(&running).unwrap(), "running");

    guard.release_gate();
    let finished = world.wait_terminal(&task);
    let state = text(field(&finished, "status")).to_owned();
    assert_contract(report(&finished).unwrap(), &state);
    assert_eq!(text(field(report(&finished).unwrap(), "state")), "present");
    gate.write_all(b"1").unwrap();
    wait_for("descendant exit", Duration::from_secs(10), || {
        (observe(&descendant) == IdentityObservation::Dead).then_some(())
    });
    guard.disarm();
}

#[test]
fn doublefork_with_a_live_intermediate_is_attributed_then_refreshed_after_reparenting() {
    let world = World::new("sv-df-gated");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let middle_gate = scratch.gate("b");
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(
        "read,init,doublefork:b,gate:a,text,result,eofwait,exit:0",
        &oracle,
    );
    guard.await_gate(Duration::from_secs(15));
    let found = oracle.wait_for(2);
    let role = |name: &str| {
        found
            .iter()
            .find(|r| r.role == name)
            .unwrap_or_else(|| panic!("{found:?}"))
    };
    let (mid, leaf) = (
        probes.record(role("df-mid"), false),
        probes.record(role("df-leaf"), true),
    );
    assert_eq!(
        role("df-leaf").ppid,
        mid.pid(),
        "the leaf was forked by the intermediate"
    );
    let mut hold = wait_for("intermediate at its gate", Duration::from_secs(10), || {
        middle_gate.accept().ok().map(|(s, _)| s)
    });

    let attributed = wait_for("the leaf attributed", Duration::from_secs(20), || {
        let json = status(scratch, &task);
        item_of(&json, &leaf).is_some().then_some(json)
    });
    let row = item_of(&attributed, &leaf).unwrap();
    assert_eq!(
        field(row, "chain").as_array().unwrap().len(),
        3,
        "leaf, intermediate, agent"
    );
    let nodes = field(report(&attributed).unwrap(), "nodes")
        .as_array()
        .unwrap();
    assert!(
        nodes
            .iter()
            .any(|n| same_identity(field(field(n, "before"), "identity"), &mid))
    );

    // The intermediate exits: the leaf is reparented, and the record of its chain remains.
    hold.write_all(b"1").unwrap();
    wait_for("the leaf reparented", Duration::from_secs(10), || {
        (ps_row(leaf.pid()).map(|r| r.0) == Some(1)).then_some(())
    });
    // The exited intermediate stays a zombie of the live agent; the leaf is what matters.
    let refreshed = status(scratch, &task);
    let row = item_of(&refreshed, &leaf).expect("the attribution survives the reparenting");
    assert_eq!(text(field(row, "state")), "alive");
    assert_eq!(text(field(report(&refreshed).unwrap(), "state")), "present");

    guard.release_gate();
    let finished = world.wait_terminal(&task);
    let state = text(field(&finished, "status")).to_owned();
    assert_contract(report(&finished).unwrap(), &state);
    assert_eq!(
        text(field(item_of(&finished, &leaf).unwrap(), "state")),
        "alive"
    );
    oracle.release_all();
    probes.finish(Duration::from_secs(10));
    oracle.close();
    guard.disarm();
}

#[test]
fn immediate_escape_is_attributed_only_with_a_valid_chain_never_reported_as_none() {
    let world = World::new("sv-df-race");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(
        "read,init,doublefork:,gate:a,text,result,eofwait,exit:0",
        &oracle,
    );
    guard.await_gate(Duration::from_secs(15));
    let found = oracle.wait_for(2);
    let leaf_registration = found.iter().find(|r| r.role == "df-leaf").unwrap();
    let leaf = probes.record(leaf_registration, true);
    std::thread::sleep(Duration::from_millis(1_200));

    guard.release_gate();
    let finished = world.wait_terminal(&task);
    let state = text(field(&finished, "status")).to_owned();
    let terminal = report(&finished).expect("a terminal report always exists");
    assert_contract(terminal, &state);
    let reasons = reasons(terminal);
    match item_of(&finished, &leaf) {
        Some(row) => {
            let length = field(row, "chain").as_array().unwrap().len();
            assert!((2..=8).contains(&length), "a valid chain: {row:?}");
            assert_eq!(text(field(terminal, "state")), "present");
        }
        None => {
            assert_eq!(text(field(terminal, "state")), "unknown");
            assert!(!reasons.is_empty());
        }
    }
    assert!(reasons.contains(&"sampling_interval".to_owned()));
    assert!(reasons.contains(&"root_exited_unattributable".to_owned()));
    oracle.release_all();
    probes.finish(Duration::from_secs(10));
    oracle.close();
    guard.disarm();
}

#[test]
fn unrelated_process_with_the_same_name_is_never_an_item() {
    let world = World::new("sv-unrelated");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let desc_gate = scratch.gate("desc");
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(SETSID, &oracle);
    guard.await_gate(Duration::from_secs(15));
    let registrations = oracle.wait_for(1);
    let probe = probes.record(&registrations[0], false);

    // Started by this test, not by the agent: the same executable, a different lineage.
    let close_and_exec = "import os, resource, sys; limit = resource.getrlimit(resource.RLIMIT_NOFILE)[0]; limit = 65536 if limit < 0 else limit; os.closerange(3, limit); os.execv(sys.argv[1], sys.argv[1:])";
    let mut stranger = Command::new("/usr/bin/python3")
        .arg("-I")
        .arg("-c")
        .arg(close_and_exec)
        .arg(scratch.bin.join("claude"))
        .arg("--descendant")
        .env_clear()
        .env("HOME", &scratch.dir)
        .env("PATH", "/usr/bin:/bin")
        .env("FAKE_PIDFILE", scratch.dir.join("stranger.pid"))
        .env("FAKE_GATES", &scratch.gates)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut gate = wait_for("stranger at its gate", Duration::from_secs(10), || {
        if let Ok((stream, _)) = desc_gate.accept() {
            return Some(stream);
        }
        if let Some(status) = stranger.try_wait().expect("observe stranger process") {
            panic!("stranger exited before reaching its gate: {status}");
        }
        None
    });
    let stranger_identity = MacIdentity
        .identity(stranger.id())
        .expect("stranger identity");
    wait_for("the real probe in status", Duration::from_secs(20), || {
        item_of(&status(scratch, &task), &probe).map(|_| ())
    });
    for _ in 0..3 {
        let current = status(scratch, &task);
        assert!(item_of(&current, &stranger_identity).is_none());
        std::thread::sleep(Duration::from_millis(600));
    }
    guard.release_gate();
    let finished = world.wait_terminal(&task);
    assert!(item_of(&finished, &stranger_identity).is_none());
    assert_eq!(
        observe(&stranger_identity),
        IdentityObservation::Matching,
        "never touched"
    );

    gate.write_all(b"1").unwrap();
    let _ = stranger.wait();
    oracle.release_all();
    probes.finish(Duration::from_secs(10));
    oracle.close();
    guard.disarm();
}

#[test]
fn cancel_reply_carries_survivors_beside_the_cascade_and_probes_stay_alive() {
    let world = World::new("sv-cancel");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(SETSID, &oracle);
    guard.await_gate(Duration::from_secs(15));
    let registrations = oracle.wait_for(1);
    let probe = probes.record(&registrations[0], false);
    wait_for("the probe in status", Duration::from_secs(20), || {
        item_of(&status(scratch, &task), &probe).map(|_| ())
    });

    let args = ["cancel", &task, "--json"].map(String::from);
    let (code, stdout, stderr) = ctl_env(scratch, "", &args, None);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let reply = parse(&stdout);
    let result = field(&reply, "result");
    let cascade = field(result, "cascade").as_object().unwrap();
    assert!(
        !cascade.contains_key("survivors"),
        "never inside the cascade"
    );
    let survivors = field(result, "survivors");
    let status_text = text(field(result, "status")).to_owned();
    assert_contract(survivors, &status_text);
    let row = field(survivors, "items")
        .as_array()
        .unwrap()
        .iter()
        .find(|row| same_identity(field(row, "identity"), &probe))
        .expect("the probe is in the cancel reply");
    assert_eq!(text(field(row, "state")), "alive");

    let finished = world.wait_terminal(&task);
    assert_eq!(text(field(&finished, "status")), "cancelled");
    assert!(
        probes.alive().len() == 1,
        "the cancelled agent's probe stays alive"
    );
    assert_eq!(
        text(field(item_of(&finished, &probe).unwrap(), "state")),
        "alive"
    );
    assert_contract(report(&finished).unwrap(), "cancelled");
    oracle.release_all();
    probes.finish(Duration::from_secs(10));
    oracle.close();
    guard.disarm();
}

#[test]
fn closing_the_oracle_socket_makes_every_probe_exit() {
    let world = World::new("sv-eof");
    let (scratch, mut oracle) = (&world.scratch, Oracle::start(&world.scratch));
    let mut guard = Guard::new(scratch, &world.agent_gate);
    let mut probes = ProbeGuard::default();
    let task = world.start(
        "read,init,doublefork:,setsid_descendant,gate:a,text,result,eofwait,exit:0",
        &oracle,
    );
    guard.await_gate(Duration::from_secs(15));
    // The intermediate exits at once; the two holding probes are the leaf and the setsid one.
    let found = oracle.wait_for(3);
    for registration in found.iter().filter(|r| r.role != "df-mid") {
        probes.record(registration, true);
    }
    assert_eq!(probes.alive().len(), 2);

    // The oracle goes away: no command is sent, the connections just close.
    oracle.close();
    probes.finish(Duration::from_secs(10));

    guard.release_gate();
    let finished = world.wait_terminal(&task);
    let state = text(field(&finished, "status")).to_owned();
    if let Some(terminal) = report(&finished) {
        assert_contract(terminal, &state);
        assert_eq!(
            text(field(terminal, "state")),
            "unknown",
            "every probe is gone"
        );
    }
    guard.disarm();
}

#[test]
fn an_unknown_observation_at_finish_is_retained_and_fails_the_test() {
    let identity = hf_domain::process::ProcessIdentity::new(
        4242,
        1_700_000_000,
        5,
        "abcdef01-2345-6789-abcd-ef0123456789".into(),
    )
    .unwrap();
    for (observation, fails) in [
        (IdentityObservation::Unknown, true),
        (IdentityObservation::Matching, true),
        (IdentityObservation::Dead, false),
        (IdentityObservation::Mismatch, false),
    ] {
        let mut guard = ProbeGuard::with_observer(move |_| observation);
        guard.push("probe", identity.clone());
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            guard.finish(Duration::from_millis(100));
        }));
        assert_eq!(outcome.is_err(), fails, "{observation:?}");
        assert_eq!(
            guard.unsettled().len(),
            usize::from(fails),
            "{observation:?}"
        );
    }
}
