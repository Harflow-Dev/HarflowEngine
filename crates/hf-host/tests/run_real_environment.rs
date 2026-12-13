#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The shipped `harflow-ctl run` with large caller environments: admission up to the
//! documented bounds, delivery of the exact environment to the agent and to its version
//! probe, and a clear refusal that changes no state beyond them.
#[path = "run_real_process/mod.rs"]
mod support;
use hf_domain::process::ProcessIdentity;
use hf_storage::{Limits, Store};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::Path,
    time::{Duration, Instant},
};
use support::retry::retry_busy;
use support::{Guard, Scratch, base_env, ctl_with, run_args};

type Vars = Vec<(OsString, OsString)>;
type Snapshot = BTreeMap<String, Vec<u8>>;

const STEPS: &str = "read,init,dumpenv,gate:a,text,result,eofwait,exit:0";
const BOUND_TEXT: &str = "The caller environment exceeds the launch bounds (at most 4096 variables, \
                          128 KiB per variable and 768 KiB in total); reduce the environment and \
                          retry. No state was changed.";
/// Variables the developer-tools Python shim adds to the agent process by itself.
const SHIM: [&str; 6] = [
    "SDKROOT",
    "CPATH",
    "LIBRARY_PATH",
    "MANPATH",
    "LC_CTYPE",
    "__CF_USER_TEXT_ENCODING",
];

fn var(key: &str, value: &str) -> (OsString, OsString) {
    (key.into(), value.into())
}
fn many(count: usize) -> Vars {
    (0..count)
        .map(|i| var(&format!("HFX_{i:05}"), &format!("value {i}")))
        .collect()
}
fn long(count: usize, bytes: usize) -> Vars {
    (0..count)
        .map(|i| var(&format!("HFX_LONG_{i}"), &"x".repeat(bytes)))
        .collect()
}
/// Empty, Unicode, newline and spacing values next to long ones.
fn awkward() -> Vars {
    vec![
        var("HFX_EMPTY", ""),
        var("HFX_UNICODE", "caf\u{e9} \u{1F980}"),
        var("HFX_NEWLINES", "one\ntwo\r\n\nthree"),
        var("HFX_SPACES", "  padded value  "),
        var("HFX_EQUALS", "a=b=c"),
    ]
}
fn expected(scratch: &Scratch, extra: &Vars) -> BTreeMap<Vec<u8>, Vec<u8>> {
    base_env(scratch, STEPS)
        .into_iter()
        .chain(extra.iter().cloned())
        .map(|(k, v)| (k.into_vec(), v.into_vec()))
        .collect()
}
/// Parses the fake agent's dump of the environment it received, without the shim's own.
fn received(path: &Path) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut fields: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    assert_eq!(
        fields.pop(),
        Some(&b""[..]),
        "every field is NUL-terminated"
    );
    assert_eq!(fields.len() % 2, 0);
    fields
        .chunks(2)
        .map(|pair| (pair[0].to_vec(), pair[1].to_vec()))
        .filter(|(k, _)| !SHIM.iter().any(|s| s.as_bytes() == &k[..]))
        .collect()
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
fn recorded_processes(root: &Path) -> Vec<ProcessIdentity> {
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
/// Admits the run with `extra` on top of the base environment and checks what the agent and
/// its version probe received.
fn admitted_run(name: &str, extra: &Vars) {
    let scratch = Scratch::new(name);
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let args = run_args(&scratch, "Run the scripted task.");
    let (code, stdout, stderr) = ctl_with(&scratch, STEPS, &args, extra);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let task = stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no task id in {stdout}"))
        .to_owned();
    guard.await_gate(Duration::from_secs(20));
    recorded_processes(&scratch.root)
        .into_iter()
        .for_each(|i| guard.observe(i));
    guard.unidentified = false;
    let want = expected(&scratch, extra);
    assert_eq!(received(&scratch.dir.join("env.dump")), want, "agent");
    assert_eq!(
        received(&scratch.dir.join("env.dump.version")),
        want,
        "version probe"
    );
    guard.release_gate();
    wait_for("a completed task", Duration::from_secs(30), || {
        let (code, text, _) = ctl_with(&scratch, "", &["status", &task, "--json"], &[]);
        (code == Some(0) && text.contains("\"status\": \"completed\"")).then_some(())
    });
    let report = guard.finish(Duration::from_secs(10));
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "{report:?}"
    );
}
fn snapshot(root: &Path) -> Snapshot {
    fn walk(dir: &Path, base: &Path, out: &mut Snapshot) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(base).unwrap().display().to_string();
            if path.is_dir() {
                out.insert(format!("{name}/"), Vec::new());
                walk(&path, base, out);
            } else {
                out.insert(name, fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = Snapshot::new();
    walk(root, root, &mut out);
    out
}
fn run_refused(scratch: &Scratch, extra: &Vars) -> String {
    let args = run_args(scratch, "Run the scripted task.");
    let (code, stdout, stderr) = ctl_with(scratch, STEPS, &args, extra);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("\"code\": \"invalid_params\""), "{stdout}");
    stdout
}
fn assert_bound_refusal(name: &str, extra: &Vars) {
    let scratch = Scratch::new(name);
    let stdout = run_refused(&scratch, extra);
    assert!(stdout.contains(BOUND_TEXT), "{stdout}");
    assert!(!scratch.root.exists(), "a refused run creates no root");
    assert!(!scratch.dir.join("starts.log").exists(), "no agent started");
}

#[test]
fn three_hundred_extra_variables_are_admitted_and_delivered() {
    admitted_run("env300", &many(300));
}

#[test]
fn an_environment_near_the_byte_bound_is_delivered_exactly() {
    let mut extra = long(5, 131_000);
    extra.push(var("HFX_LAST", &"y".repeat(100_000)));
    extra.extend(awkward());
    admitted_run("envbound", &extra);
}

#[test]
fn more_than_the_entry_bound_is_refused_with_the_bound_text() {
    assert_bound_refusal("envcount", &many(4097));
}

#[test]
fn a_variable_over_the_record_bound_is_refused_with_the_bound_text() {
    assert_bound_refusal("envrecord", &long(1, 131_100));
}

#[test]
fn a_total_over_the_byte_bound_is_refused_with_the_bound_text() {
    assert_bound_refusal("envtotal", &long(7, 131_000));
}

#[test]
fn an_over_bound_run_leaves_an_existing_store_unchanged() {
    let scratch = Scratch::new("envstore");
    drop(
        Store::initialize_runtime(
            &scratch.root,
            Limits::default(),
            Instant::now() + Duration::from_secs(10),
            hf_platform::lease::shared(),
            hf_host::task_runtime::store_options::suppressed(),
        )
        .unwrap(),
    );
    let before = snapshot(&scratch.root);
    let stdout = run_refused(&scratch, &long(7, 131_000));
    assert!(stdout.contains(BOUND_TEXT), "{stdout}");
    assert_eq!(snapshot(&scratch.root), before, "the store is unchanged");
    assert!(!scratch.dir.join("starts.log").exists(), "no agent started");
}

#[test]
fn non_utf8_text_keeps_the_generic_refusal() {
    let scratch = Scratch::new("envutf8");
    let stdout = run_refused(
        &scratch,
        &vec![("HFX_BAD".into(), OsString::from_vec(vec![0xff, 0xfe]))],
    );
    assert!(
        stdout.contains("Standalone launch admission refused or incomplete."),
        "{stdout}"
    );
    assert!(!stdout.contains("launch bounds"), "{stdout}");
    assert!(!scratch.root.exists(), "a refused run creates no root");
}
