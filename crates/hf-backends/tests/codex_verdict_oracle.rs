#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Python `assert_safe` verdicts on mutated argvs (the evasion tables of test_backends.py and a
//! per-check family for every check) against the Rust `verify`. Rule: Rust refuses wherever Python
//! refuses. Where Python accepts and Rust refuses, the row must be named in differences.txt, and
//! every difference rule must still fire. Fixtures: tests/fixtures/codex_launch_p23b.
#[path = "codex_oracle_support/mod.rs"]
mod oracle;

use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest};
use hf_backends::codex::CodexLaunch;
use hf_domain::launch_options::{LaunchOptions, LaunchPlan, ReasoningEffort, StdinPlan};
use oracle::*;
use std::collections::BTreeMap;

const VERDICTS: &str = include_str!("fixtures/codex_launch_p23b/verdicts.txt");
const DIFFERENCES: &str = include_str!("fixtures/codex_launch_p23b/differences.txt");

struct Row {
    id: String,
    options: LaunchOptions,
    prompt: String,
    plan: Option<LaunchPlan>,
    python_ok: bool,
}

/// Builds the request and mutated plan of one row. `None` plan: Rust cannot express the stdin
/// wiring (a devnull stdin that also carries input bytes), which Python refuses.
fn row(line: &str) -> Row {
    let f: Vec<&str> = line.split('\t').collect();
    let text = prompt(f[6]);
    let mut options = launch_options(&f);
    options.reasoning_effort = optional_hex(f[4]).and_then(|e| ReasoningEffort::parse(&e));
    let initial = match f[8] {
        "-" => None,
        "@prompt" => Some(text.as_bytes().to_vec()),
        hex => Some(unhex(hex)),
    };
    let stdin = match (f[7], initial) {
        ("devnull", None) => Some(StdinPlan::Null),
        ("devnull", Some(_)) => None,
        ("pipe", bytes) => Some(StdinPlan::Live(bytes.unwrap_or_default())),
        ("pipe_once", bytes) => Some(StdinPlan::PipeOnce(bytes.unwrap_or_default())),
        other => panic!("stdin {other:?}"),
    };
    let env: Vec<(String, String)> = if f[9] == "-" {
        Vec::new()
    } else {
        f[9].split(',')
            .map(|pair| pair.split_once('=').unwrap())
            .map(|(k, v)| (hex_text(k), hex_text(v)))
            .collect()
    };
    let argv = args(f[10], &text);
    let prompt_arg = matches!(stdin, Some(StdinPlan::Null))
        .then(|| argv.len().wrapping_sub(1))
        .filter(|i| *i < argv.len());
    Row {
        id: f[0].to_owned(),
        options,
        prompt: text,
        plan: stdin.map(|stdin| LaunchPlan {
            args: argv,
            stdin,
            env,
            prompt_arg,
        }),
        python_ok: f[11] == "ok",
    }
}

fn rules() -> Vec<(&'static str, &'static str)> {
    DIFFERENCES
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut parts = l.splitn(2, '\t');
            (parts.next().unwrap(), parts.next().unwrap())
        })
        .collect()
}

#[test]
fn rust_refuses_wherever_python_refuses_and_every_extra_refusal_is_listed() {
    let planner = CodexLaunch::default();
    let rules = rules();
    let mut used: BTreeMap<&str, usize> = rules.iter().map(|(k, _)| (*k, 0)).collect();
    let (mut rows, mut python_ok, mut both_ok) = (0, 0, 0);
    let (mut unlisted, mut bugs): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for line in VERDICTS.lines() {
        let r = row(line);
        rows += 1;
        let Some(plan) = &r.plan else {
            assert!(!r.python_ok, "{}", r.id);
            continue;
        };
        let request = LaunchRequest {
            session: None,
            prompt: &r.prompt,
            cwd: "/tmp/repo",
            options: &r.options,
        };
        let rust_ok = planner.verify(&request, plan).is_ok();
        // A mutation that leaves the plan equal to the canonical one changes nothing: it must be
        // accepted, and no rule may authorise refusing it.
        // Every base request is valid, so planning it must succeed before any exception applies.
        let canonical = planner.plan(&request);
        if canonical.is_err() && !hf_domain::text::py_is_blank(&r.prompt) {
            bugs.push(format!("{} (a valid request does not plan)", r.id));
        }
        let identity = canonical.is_ok_and(|canonical| canonical == *plan);
        if identity && !rust_ok {
            bugs.push(format!("{} (identity mutation refused)", r.id));
        }
        let listed = rules.iter().find(|(key, _)| r.id.contains(key));
        if !r.python_ok {
            if rust_ok {
                bugs.push(r.id.clone());
            }
            continue;
        }
        python_ok += 1;
        match (rust_ok, listed) {
            (true, None) => both_ok += 1,
            (false, Some((key, _))) if !identity => *used.get_mut(key).unwrap() += 1,
            (false, Some(_)) => {}
            (true, Some(_)) => both_ok += 1,
            (false, None) => unlisted.push(r.id.clone()),
        }
    }
    assert!(
        bugs.is_empty(),
        "Python refuses and Rust accepts, or an identity mutation is refused:\n{}",
        bugs.join("\n")
    );
    assert!(
        unlisted.is_empty(),
        "Python accepts, Rust refuses, no rule says why:\n{}",
        unlisted.join("\n")
    );
    for (key, count) in &used {
        assert!(*count > 0, "difference rule {key} matched nothing");
    }
    assert!(
        rows > 1500 && both_ok > 40 && python_ok >= both_ok,
        "{rows} {python_ok} {both_ok}"
    );
}
