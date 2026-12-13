#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! The spawn specification's separate argument and environment budgets, and a real spawn
//! that hands a large generated environment to a controlled child.
use hf_domain::{
    environment::{
        MAX_ENVIRONMENT_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_ENVIRONMENT_KEY_BYTES,
        MAX_ENVIRONMENT_RECORD_BYTES,
    },
    process::ProcessExit,
};
use hf_platform::process::{MacIdentity, RetainedOwnedChild, SpawnSpec, WaitOutcome};
use std::{
    ffi::OsString,
    fs,
    time::{Duration, Instant},
};

// The developer-tools shim at /usr/bin/python3 adds its own variables, so the comparison
// covers exactly the `HFX_` keys the test passes.
const COMPARE: &str = r#"import os, sys
n = int(sys.argv[1])
want = {"HFX_%04d" % i: "v%d-" % i + "x" * ((i * 37) % 61) for i in range(n)}
got = {k: v for k, v in os.environ.items() if k.startswith("HFX_")}
sys.exit(0 if got == want else 1)
"#;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}
fn os(text: impl Into<OsString>) -> OsString {
    text.into()
}
fn python(code: &str, extra: Vec<OsString>, environment: Vec<(OsString, OsString)>) -> SpawnSpec {
    let mut args = vec![os("-I"), os("-S"), os("-c"), os(code)];
    args.extend(extra);
    SpawnSpec {
        executable: "/usr/bin/python3".into(),
        cwd: fs::canonicalize(std::env::current_dir().unwrap()).unwrap(),
        args,
        environment,
        capture_limit: 0,
    }
}
fn generated(count: usize) -> Vec<(OsString, OsString)> {
    (0..count)
        .map(|i| {
            (
                os(format!("HFX_{i:04}")),
                os(format!("v{i}-{}", "x".repeat((i * 37) % 61))),
            )
        })
        .collect()
}
/// Runs the spec to completion; `None` when the specification is refused before any spawn.
fn run(spec: SpawnSpec) -> Option<ProcessExit> {
    let mut child = RetainedOwnedChild::spawn(spec, &MacIdentity, deadline()).ok()?;
    child.close_stdin();
    match child.wait_until(deadline(), || false).unwrap() {
        WaitOutcome::Exited(exit) => Some(exit),
        other => panic!("child did not exit: {other:?}"),
    }
}
fn assert_admitted(spec: SpawnSpec) {
    assert_eq!(run(spec), Some(ProcessExit::Code(0)));
}
fn assert_refused(spec: SpawnSpec) {
    assert_eq!(run(spec), None, "an over-bound specification was admitted");
}
fn entry(key: &str, value_bytes: usize) -> (OsString, OsString) {
    (os(key), os("v".repeat(value_bytes)))
}

#[test]
fn environment_count_boundary() {
    let at = generated(MAX_ENVIRONMENT_ENTRIES);
    assert_admitted(python("pass", vec![], at));
    assert_refused(python(
        "pass",
        vec![],
        generated(MAX_ENVIRONMENT_ENTRIES + 1),
    ));
}

#[test]
fn environment_record_boundary() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 3;
    assert_admitted(python("pass", vec![], vec![entry("K", at)]));
    assert_refused(python("pass", vec![], vec![entry("K", at + 1)]));
    let key = "K".repeat(MAX_ENVIRONMENT_KEY_BYTES);
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 2 - MAX_ENVIRONMENT_KEY_BYTES;
    assert_admitted(python("pass", vec![], vec![entry(&key, at)]));
    assert_refused(python("pass", vec![], vec![entry(&key, at + 1)]));
}

#[test]
fn environment_key_boundary() {
    let key = "K".repeat(MAX_ENVIRONMENT_KEY_BYTES + 1);
    assert_refused(python("pass", vec![], vec![entry(&key, 0)]));
}

#[test]
fn environment_total_boundary() {
    let value = MAX_ENVIRONMENT_BYTES / 6 - 11;
    let exact: Vec<_> = ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|k| entry(k, value))
        .collect();
    assert_admitted(python("pass", vec![], exact.clone()));
    let mut over = exact;
    over[5] = entry("F", value + 1);
    assert_refused(python("pass", vec![], over));
}

#[test]
fn argument_budget_is_separate_and_unchanged() {
    let fixed = ["-I", "-S", "-c", "pass"]
        .iter()
        .map(|a| a.len())
        .sum::<usize>();
    let one = |size| vec![os("a".repeat(size))];
    assert_admitted(python("pass", one(65_536 - fixed), vec![]));
    assert_refused(python("pass", one(65_536 - fixed + 1), vec![]));
    let many = |extra: usize| (0..extra).map(|_| os("a")).collect::<Vec<_>>();
    assert_admitted(python("pass", many(124), vec![]));
    assert_refused(python("pass", many(125), vec![]));
}

#[test]
fn full_argument_and_environment_budgets_hold_together() {
    let fixed = ["-I", "-S", "-c", "pass"]
        .iter()
        .map(|a| a.len())
        .sum::<usize>();
    let value = MAX_ENVIRONMENT_BYTES / 6 - 11;
    let exact: Vec<_> = ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|k| entry(k, value))
        .collect();
    assert_admitted(python("pass", vec![os("a".repeat(65_536 - fixed))], exact));
}

#[test]
fn a_large_generated_environment_reaches_the_child_exactly() {
    assert_admitted(python(COMPARE, vec![os("3000")], generated(3000)));
}

#[test]
fn the_comparison_child_detects_a_difference() {
    let mut changed = generated(50);
    changed[7].1 = os("different");
    assert_eq!(
        run(python(COMPARE, vec![os("50")], changed)),
        Some(ProcessExit::Code(1))
    );
    assert_eq!(
        run(python(COMPARE, vec![os("51")], generated(50))),
        Some(ProcessExit::Code(1))
    );
}
