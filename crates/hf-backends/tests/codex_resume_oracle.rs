#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "codex_oracle_support/mod.rs"]
mod oracle;
#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::PlanRefusal;
use hf_backends::codex::CodexLaunch;
use hf_domain::launch_options::{LaunchPlan, StdinPlan};
use oracle::{args, hex_text, launch_options, prompt, turn_cap};
use support::request;

const PLANS: &str = include_str!("fixtures/codex_resume_p23c/plans.txt");
const VERDICTS: &str = include_str!("fixtures/codex_resume_p23c/verdicts.txt");

fn invocation(mode: &str, encoded: &str, text: &str) -> LaunchPlan {
    let args = args(encoded, text);
    let (stdin, prompt_arg) = match mode {
        "devnull" => (StdinPlan::Null, args.len().checked_sub(1)),
        "pipe_once" => (StdinPlan::PipeOnce(text.as_bytes().to_vec()), None),
        _ => panic!("unknown stdin mode {mode}"),
    };
    LaunchPlan {
        args,
        stdin,
        env: Vec::new(),
        prompt_arg,
    }
}

fn refusal(kind: &str, message: &str) -> PlanRefusal {
    match (kind, message) {
        ("ValueError", "resuming codex needs the thread id its first run reported") => {
            PlanRefusal::Unsafe("resuming codex needs the thread id its first run reported")
        }
        ("ValueError", "prompt must be a non-empty string") => PlanRefusal::InvalidPrompt,
        (
            "UnsupportedCapability",
            "the codex CLI has no turn cap, so max_turns=3 cannot be honoured; omit it rather than have it silently ignored"
            | "the codex backend cannot enable network at freedom 'read_only'; network=True is accepted only at ['write_in_repo', 'publish', 'unrestricted'] — see its network_control caveats for why"
            | "the codex backend cannot block network at freedom 'unrestricted'; network=False is accepted only at ['read_only', 'write_in_repo', 'publish']",
        ) => PlanRefusal::Capability,
        ("UnsafeInvocationError", "-m names no model") => PlanRefusal::Unsafe("-m names no model"),
        (
            "UnsafeInvocationError",
            "-m was given '-x', which codex would parse as an option rather than a value",
        ) => PlanRefusal::Unsafe("option value that codex would parse as an option"),
        _ => panic!("unmapped Python error {kind}: {message}"),
    }
}

#[test]
fn resume_plans_match_python() {
    let planner = CodexLaunch::default();
    let mut compared = 0;
    for line in PLANS.lines() {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f.len(), 12);
        let mut options = launch_options(&f);
        options.max_turns = turn_cap(f[8]);
        let text = prompt(f[6]);
        let cwd = hex_text(f[5]);
        let thread = hex_text(f[7]);
        let req = request(&options, &cwd, &text);
        let got = planner.plan_resume(&req, &thread);
        match f[9] {
            "ok" => {
                let want = invocation(f[10], f[11], &text);
                assert_eq!(got, Ok(want.clone()), "{}", f[0]);
                planner.verify_resume(&req, &thread, &want).expect(f[0]);
            }
            "err" => assert_eq!(got, Err(refusal(f[10], &hex_text(f[11]))), "{}", f[0]),
            other => panic!("unknown outcome {other}"),
        }
        compared += 1;
    }
    assert_eq!(compared, 218);
}

const DIFFERENCES: [(&str, &str, usize); 8] = [
    ("swapped", "thread id differs from the request", 4),
    ("other_thread", "thread id differs from the request", 6),
    ("empty_thread", "thread id differs from the request", 6),
    (
        "other_prompt",
        "positional prompt differs from the request",
        4,
    ),
    (
        "start_shape",
        "expected exactly two positional arguments after `--`",
        6,
    ),
    ("drop_2", "expected exactly one --skip-git-repo-check", 6),
    ("model_resume_added", "-m differs from the request", 5),
    (
        "second_effort",
        "reasoning effort override differs from the request",
        5,
    ),
];

#[test]
fn resume_verdicts_match_python_with_explicit_stricter_checks() {
    let planner = CodexLaunch::default();
    let mut hits = [0; DIFFERENCES.len()];
    let mut compared = 0;
    for line in VERDICTS.lines() {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f.len(), 11);
        let id = f[0];
        let mutation = id.rsplit_once('-').unwrap().1;
        let options = launch_options(&f);
        let text = prompt(f[6]);
        let cwd = hex_text(f[5]);
        let thread = hex_text(f[7]);
        let plan = invocation(f[8], f[9], &text);
        let got = planner.verify_resume(&request(&options, &cwd, &text), &thread, &plan);
        match f[10] {
            "err" => assert!(got.is_err(), "{id}"),
            "ok" => {
                if let Some(index) = DIFFERENCES.iter().position(|row| row.0 == mutation) {
                    assert_eq!(got, Err(PlanRefusal::Unsafe(DIFFERENCES[index].1)), "{id}");
                    hits[index] += 1;
                } else {
                    assert_eq!(got, Ok(()), "{id}");
                }
            }
            other => panic!("unknown verdict {other}"),
        }
        compared += 1;
    }
    for ((mutation, _, count), actual) in DIFFERENCES.into_iter().zip(hits) {
        assert_eq!(actual, count, "{mutation}");
    }
    assert_eq!(compared, 296);
}
