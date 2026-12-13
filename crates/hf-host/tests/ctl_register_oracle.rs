#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the recorded Python reference runs of `register-artifact` against the built
//! `harflow-ctl`. A verified caller is a real `harflow-ctl run` with the scripted agent; each
//! recorded step runs as a child of that agent (the `serve` step of the fake), with the
//! step's marker variables injected here because `run` does not inject them. Direct callers
//! run as children of this test. Only artifact ids (compared as first-seen ordinals, so a
//! duplicate must repeat its id), times, device, inode and mtime values, task ids,
//! repository paths and `product_version` are normalized. Every other difference is listed
//! in `DIFFERENCES` with its reason.
#[path = "ctl_register_oracle/normalize.rs"]
mod normalize;
#[path = "run_real_process/mod.rs"]
mod support;
#[path = "ctl_register_oracle/world.rs"]
mod world;
use hf_domain::process::ProcessIdentity;
use hf_domain::workflow::json::Json;
use hf_storage::{Limits as StoreLimits, Store};
use normalize::normalize;
use std::{
    fs,
    io::Write,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use support::{Guard, Scratch, ctl};
use world::{World, fixture, get, items, make_files, text};

static SERIAL: Mutex<()> = Mutex::new(());
const OTHER: &str = "fedcba9876543210fedcba9876543210";
const SERVE: &str = "read,init,serve:reg,text,result,eofwait,exit:0";

/// A deliberate difference from the recording, in normalized form.
struct Difference {
    case: &'static str,
    step: usize,
    reason: &'static str,
    exit: i32,
    stdout: &'static str,
    stderr: &'static str,
}

const USAGE_KEYS: &str = "Usage error documents are written by the existing ctl renderer with sorted keys, as for every other ctl command; the reference writes its envelope order (ledger P-R10B-8).";

const DIFFERENCES: &[Difference] = &[
    Difference {
        case: "usage",
        step: 4,
        reason: USAGE_KEYS,
        exit: 2,
        stdout: "{\"error\": {\"code\": \"usage\", \"message\": \"argument --kind: invalid choice: 'bad' (choose from 'screenshot', 'log', 'report', 'other')\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        stderr: "harflow-ctl register-artifact: error: argument --kind: invalid choice: 'bad' (choose from 'screenshot', 'log', 'report', 'other')\n",
    },
    Difference {
        case: "usage",
        step: 9,
        reason: USAGE_KEYS,
        exit: 2,
        stdout: "{\"error\": {\"code\": \"usage\", \"message\": \"argument --note: expected one argument\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        stderr: "harflow-ctl register-artifact: error: argument --note: expected one argument\n",
    },
];

fn recorded_processes(root: &Path) -> Vec<ProcessIdentity> {
    support::retry::retry_busy(|cutoff| {
        Store::open_with(
            root,
            StoreLimits::default(),
            cutoff,
            hf_platform::lease::shared(),
            hf_host::task_runtime::store_options::suppressed(),
        )?
        .retained_runtime_processes(8, cutoff)
    })
}

fn accept(listener: &std::os::unix::net::UnixListener) -> UnixStream {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => panic!("the agent never connected: {error}"),
        }
    }
}

fn expected_for(
    case: &str,
    index: usize,
    recorded: (i32, String, String),
) -> (i32, String, String) {
    match DIFFERENCES
        .iter()
        .find(|d| d.case == case && d.step == index)
    {
        Some(difference) => {
            assert!(!difference.reason.is_empty());
            (
                difference.exit,
                difference.stdout.to_owned(),
                difference.stderr.to_owned(),
            )
        }
        None => recorded,
    }
}

/// A real run with the scripted agent that serves the steps; returns the task id and the
/// connection to the agent.
fn launch_agent(
    world: &World<'_>,
    gate: &std::os::unix::net::UnixListener,
    guard: &mut Guard<'_>,
) -> (String, UnixStream) {
    let args = [
        "run",
        "--backend",
        "claude",
        "--freedom",
        "unrestricted",
        "--repo",
        &world.repo,
        "--prompt",
        "Register artifacts.",
        "--json",
    ];
    let (code, stdout, stderr) = ctl(world.scratch, SERVE, &args);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let task = stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .to_owned();
    recorded_processes(&world.scratch.root)
        .into_iter()
        .for_each(|i| guard.observe(i));
    guard.unidentified = false;
    (task, accept(gate))
}

fn compare_steps(world: &mut World<'_>, case: &Json) {
    let id = text(case, "id").unwrap();
    let (mut recorded_ids, mut actual_ids) = (Vec::new(), Vec::new());
    for (index, step) in items(case, "steps").iter().enumerate() {
        if let Some(change) = get(step, "mutate").as_array() {
            let target = Path::new(&world.repo).join(change[1].as_str().unwrap());
            fs::write(target, change[2].as_str().unwrap()).unwrap();
        }
        let ran = world.run(step);
        let recorded = (
            match get(step, "exit") {
                Json::Int(value) => i32::try_from(value.to_i64().unwrap()).unwrap(),
                other => panic!("{other:?}"),
            },
            text(step, "stdout").unwrap().to_owned(),
            text(step, "stderr").unwrap().to_owned(),
        );
        let (exit, out, err) = expected_for(id, index, recorded);
        let expected = (
            exit,
            normalize(&out, &mut recorded_ids),
            normalize(&err, &mut recorded_ids),
        );
        let actual = (
            ran.exit,
            normalize(&world.generalize(&ran.stdout), &mut actual_ids),
            normalize(&world.generalize(&ran.stderr), &mut actual_ids),
        );
        let argv = items(step, "argv");
        assert_eq!(actual, expected, "case {id} step {index}: {argv:?}");
    }
}

/// Lets the served task finish and accounts for every process it started.
fn finish_agent(world: &mut World<'_>, guard: &mut Guard<'_>) {
    let Some(mut link) = world.link.take() else {
        guard.disarm();
        return;
    };
    link.write_all(b"{\"exit\":true}\n").unwrap();
    guard.release_gate();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let (code, stdout, _) = ctl(world.scratch, "", &["status", &world.task, "--json"]);
        if code == Some(0) && stdout.contains("\"status\": \"completed\"") {
            break;
        }
        assert!(Instant::now() < end, "the task did not complete: {stdout}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = guard.finish(Duration::from_secs(10));
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "{report:?}"
    );
}

fn replay(case: &Json) {
    let id = text(case, "id").unwrap();
    let scratch = Scratch::new_at(&format!("reg-{id}"), Path::new("/tmp"));
    let gate = scratch.gate("reg");
    let mut guard = Guard::new(&scratch, &gate);
    let repo = scratch.dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    make_files(&repo, &scratch.dir, get(case, "files"));
    let mut world = World {
        scratch: &scratch,
        repo: repo.to_str().unwrap().to_owned(),
        // A root with no run still names a well-formed task id in the markers.
        task: "0123456789abcdef0123456789abcdef".to_owned(),
        link: None,
    };
    match text(case, "seed").unwrap() {
        "wrapper" => {
            let (task, link) = launch_agent(&world, &gate, &mut guard);
            world.task = task;
            world.link = Some(link);
        }
        "empty" => {
            fs::create_dir(&scratch.root).unwrap();
            fs::set_permissions(&scratch.root, fs::Permissions::from_mode(0o700)).unwrap();
        }
        _ => {}
    }
    compare_steps(&mut world, case);
    if matches!(text(case, "seed"), Some("missing" | "empty")) {
        let created = fs::read_dir(&scratch.root).map_or(0, Iterator::count);
        assert_eq!(created, 0, "a refusal creates nothing under the root");
    }
    finish_agent(&mut world, &mut guard);
}

fn case(name: &str) {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let document = fixture();
    let found = items(&document, "cases")
        .iter()
        .find(|case| text(case, "id") == Some(name))
        .unwrap_or_else(|| panic!("no recorded case {name}"));
    replay(found);
}

#[test]
fn usage() {
    case("usage");
}
#[test]
fn human() {
    case("human");
}
#[test]
fn markers() {
    case("markers");
}
#[test]
fn success() {
    case("success");
}
#[test]
fn paths() {
    case("paths");
}
#[test]
fn cap() {
    case("cap");
}
#[test]
fn missing_root() {
    case("missing-root");
}
#[test]
fn empty_root() {
    case("empty-root");
}
