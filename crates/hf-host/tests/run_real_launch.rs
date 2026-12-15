#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The shipped `harflow-ctl run` with freedoms, options and capped stdin shapes against the
//! scripted agent: what the agent was launched with (argv, stdin kind and bytes) and what the
//! task then discloses (freedom, enforcement, cap, effort, model, live input).
#[path = "run_real_process/mod.rs"]
mod support;
use std::sync::Mutex;
use std::{
    fs,
    time::{Duration, Instant},
};
use support::{Guard, Scratch, ctl};

/// Each case starts real processes; one at a time keeps every run inside its command budget.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const SESSION_FLAG: &str = "\"--session-id\", \"";
const COMMON: &str = "\"-p\", \"--output-format\", \"stream-json\", \"--verbose\", \"--include-partial-messages\", \"--permission-mode\", ";

struct Outcome {
    argv: String,
    stdin: Vec<u8>,
    status: String,
}

fn assert_initial_event(events: &str, prompt: &str) {
    let page = hf_interfaces::workflow::json_text::parse(events).unwrap();
    let events = page
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("events")
        .unwrap()
        .as_array()
        .unwrap();
    let initial = events[0].as_object().unwrap();
    assert_eq!(
        initial.get("kind").and_then(|v| v.as_str()),
        Some("user_message")
    );
    assert_eq!(
        initial.get("source").and_then(|v| v.as_str()),
        Some("initial")
    );
    assert_eq!(initial.get("text").and_then(|v| v.as_str()), Some(prompt));
    assert!(initial.get("raw_offset").is_none());
    assert!(initial.get("source_ts").is_none());
}

/// The one refusal a host that cannot qualify the caller chain gives to every run.
const HOST_LIMIT: &str = "Standalone launch admission refused or incomplete.";

/// Whether this host can run a task at all, decided once by the first-checkpoint launch
/// (unrestricted, no options). Only that exact refusal skips; anything else is a failure.
fn host_can_run() -> bool {
    static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READY.get_or_init(|| {
        match launch(
            "launch-host",
            &["--freedom", "unrestricted"],
            "Run the scripted task.",
            "read,init,text,result,eofwait,exit:0",
            true,
        ) {
            Ok(_) => true,
            Err(refusal) if refusal.contains(HOST_LIMIT) => {
                eprintln!("run refused by this host; launch coverage skipped: {refusal}");
                false
            }
            Err(other) => panic!("the baseline launch failed unexpectedly: {other}"),
        }
    })
}

/// Runs one task to completion and returns what the agent saw and the final status document.
/// `None` only on a host that cannot run tasks at all (`host_can_run`); once it can, every
/// failure is a test failure and cleanup stays armed.
fn run_shape(name: &str, flags: &[&str], prompt: &str, steps: &str) -> Option<Outcome> {
    if !host_can_run() {
        return None;
    }
    Some(launch(name, flags, prompt, steps, false).unwrap_or_else(|failure| panic!("{failure}")))
}

/// One launch; `Err` carries the refusal output of a run that was not accepted.
fn launch(
    name: &str,
    flags: &[&str],
    prompt: &str,
    steps: &str,
    verify_initial: bool,
) -> Result<Outcome, String> {
    let _serial = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let scratch = Scratch::new(name);
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let mut args: Vec<String> = ["run", "--backend", "claude", "--repo"]
        .into_iter()
        .map(String::from)
        .chain([
            scratch.dir.display().to_string(),
            "--prompt".into(),
            prompt.into(),
        ])
        .chain(flags.iter().map(|f| (*f).to_owned()))
        .chain(["--json".into()])
        .collect();
    args.shrink_to_fit();
    let (code, stdout, stderr) = ctl(&scratch, steps, &args);
    if code != Some(0) {
        // Disarmed only for the known host limit: nothing started. Any other refusal keeps
        // the scratch and fails the test.
        if code == Some(1) && stdout.contains(HOST_LIMIT) {
            // The convention of run_real_process.rs: a definite pre-T0 refusal, no root.
            assert!(
                stdout.contains("\"code\": \"invalid_params\""),
                "{stdout}{stderr}"
            );
            assert!(!scratch.root.exists(), "a refusal leaves no root");
            guard.disarm();
        }
        return Err(format!("run exited {code:?}: {stdout}{stderr}"));
    }
    let task = stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no task id in {stdout}"))
        .to_owned();
    let end = Instant::now() + Duration::from_secs(60);
    let status = loop {
        let (code, text, _) = ctl(&scratch, "", &["status", &task, "--json"]);
        if code == Some(0) && text.contains("\"status\": \"completed\"") {
            break text;
        }
        assert!(
            !text.contains("\"status\": \"failed\""),
            "task failed: {text}"
        );
        assert!(
            Instant::now() < end,
            "timed out waiting for completion: {text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    if verify_initial {
        let (code, events, stderr) = ctl(
            &scratch,
            "",
            &["task-events", &task, "--all-kinds", "--json"],
        );
        assert_eq!(code, Some(0), "{events}{stderr}");
        assert_initial_event(&events, prompt);
    }
    let outcome = Outcome {
        argv: fs::read_to_string(scratch.dir.join("argv.json")).unwrap(),
        stdin: fs::read(scratch.dir.join("argv.json.stdin")).unwrap_or_default(),
        status,
    };
    guard.unidentified = false;
    let report = guard.finish(Duration::from_secs(10));
    assert!(report.kept.is_empty(), "{report:?}");
    Ok(outcome)
}

#[test]
fn read_only_runs_live_with_plan_mode_and_deny_patterns() {
    if !host_can_run() {
        return;
    }
    let run = launch(
        "launch-ro",
        &[
            "--freedom",
            "read_only",
            "--background-requirement",
            "required",
        ],
        "Inspect the tree.",
        "read,init,text,result,eofwait,exit:0",
        true,
    )
    .unwrap();
    assert!(
        run.argv.contains("\"stdin_kind\": \"pipe\""),
        "{}",
        run.argv
    );
    assert!(run.argv.contains(&format!("{COMMON}\"plan\", \"--disallowedTools\", \"Bash(git commit:*),Bash(git push:*)\", \"--input-format\", \"stream-json\", {SESSION_FLAG}")));
    for expected in [
        "\"freedom\": \"read_only\"",
        "\"live_input\": true",
        "\"local_commit\": \"denied\"",
        "\"mechanism\": \"claude --permission-mode plan + deny patterns",
        "Read-only describes agent tool permissions",
    ] {
        assert!(run.status.contains(expected), "{expected}: {}", run.status);
    }
}

#[test]
fn capped_small_prompt_is_positional_with_null_stdin() {
    let Some(run) = run_shape(
        "launch-pos",
        &["--freedom", "write_in_repo", "--max-turns", "2"],
        "Fix the parser.",
        "capped",
    ) else {
        return;
    };
    assert!(
        run.argv.contains("\"stdin_kind\": \"devnull\""),
        "{}",
        run.argv
    );
    assert!(run.argv.contains(&format!("{COMMON}\"acceptEdits\", \"--disallowedTools\", \"Bash(git commit:*),Bash(git push:*)\", \"--max-turns\", \"2\", {SESSION_FLAG}")));
    assert!(
        run.argv.contains("\", \"--\", \"Fix the parser.\"]"),
        "{}",
        run.argv
    );
    for expected in [
        "\"freedom\": \"write_in_repo\"",
        "\"max_turns\": 2",
        "\"live_input\": false",
        "\"input_channel\": \"not_applicable\"",
    ] {
        assert!(run.status.contains(expected), "{expected}: {}", run.status);
    }
}

/// The largest prompt that stays positional: exactly 32 KiB of UTF-8, delivered in argv with
/// stdin /dev/null, one byte short of the one-shot shape.
#[test]
fn capped_prompt_of_exactly_32_kib_stays_positional() {
    let prompt = "z".repeat(32 * 1024);
    let Some(run) = run_shape(
        "launch-32k",
        &["--freedom", "write_in_repo", "--max-turns", "2"],
        &prompt,
        "capped",
    ) else {
        return;
    };
    assert!(
        run.argv.contains("\"stdin_kind\": \"devnull\""),
        "{}",
        run.argv
    );
    assert!(
        run.argv
            .contains(&format!("\"--\", \"{prompt}\"], \"stdin_kind\"")),
        "the argv tail is the prompt"
    );
    assert!(run.status.contains("\"live_input\": false"));
}

fn pipe_once(name: &str, prompt: &str) -> Option<Outcome> {
    run_shape(
        name,
        &["--freedom", "publish", "--max-turns", "2"],
        prompt,
        "readall,init,text,result,exit:0",
    )
}

#[test]
fn capped_large_prompt_is_one_shot_stdin_that_ends_at_eof() {
    let prompt = "p".repeat(40 * 1024);
    let Some(run) = pipe_once("launch-once", &prompt) else {
        return;
    };
    assert!(
        run.argv.contains("\"stdin_kind\": \"pipe\""),
        "{}",
        run.argv
    );
    assert_eq!(run.stdin, prompt.as_bytes());
    assert!(
        run.argv
            .contains("\"--input-format\", \"text\", \"--session-id\"")
    );
    assert!(!run.argv.contains("\"--\""));
    for expected in [
        "\"freedom\": \"publish\"",
        "\"publish_attempts_allowed\": true",
        "\"local_commit\": \"allowed\"",
        "\"live_input\": false",
    ] {
        assert!(run.status.contains(expected), "{expected}: {}", run.status);
    }
}

/// The ctl argument list cannot carry a full 1 MiB prompt (ARG_MAX), so the largest accepted by
/// the operating system stands in; it exercises the bounded non-blocking one-shot write.
#[test]
fn capped_very_large_prompt_is_delivered_completely() {
    let prompt = "q".repeat(800 * 1024);
    let Some(run) = pipe_once("launch-big", &prompt) else {
        return;
    };
    assert_eq!(run.stdin.len(), prompt.len());
    assert_eq!(run.stdin, prompt.as_bytes());
}

/// A reader that closes its input early, or reads a prefix and leaves, is not a launch failure:
/// the run settles normally and the pipe accepted fewer bytes than the prompt has.
#[test]
fn capped_prompt_with_an_early_reader_exit_settles_normally() {
    let prompt = "r".repeat(800 * 1024);
    for (name, steps) in [
        ("launch-early", "earlyclose,init,text,result,exit:0"),
        ("launch-prefix", "prefix:1024,init,text,result,exit:0"),
    ] {
        let Some(run) = run_shape(name, &["--max-turns", "2"], &prompt, steps) else {
            return;
        };
        assert!(
            run.stdin.len() < prompt.len(),
            "{name}: {}",
            run.stdin.len()
        );
        assert!(run.status.contains("\"status\": \"completed\""));
    }
}

#[test]
fn unrestricted_with_options_discloses_model_effort_and_the_network_notice() {
    let Some(run) = run_shape(
        "launch-opts",
        &[
            "--freedom",
            "unrestricted",
            "--model",
            "sonnet",
            "--reasoning-effort",
            "xhigh",
            "--network",
            "true",
        ],
        "Work.",
        "read,init,text,result,eofwait,exit:0",
    ) else {
        return;
    };
    assert!(
        run.argv.contains(
            "\"--model\", \"sonnet\", \"--effort\", \"xhigh\", \"--input-format\", \"stream-json\""
        ),
        "{}",
        run.argv
    );
    for expected in [
        "\"model\": \"sonnet\"",
        "\"reasoning_effort\": \"xhigh\"",
        "\"network_access\": \"not_controlled\"",
        "network=True was accepted",
    ] {
        assert!(run.status.contains(expected), "{expected}: {}", run.status);
    }
}

#[test]
fn refusals_carry_the_python_texts_and_start_nothing() {
    let cases: [(&[&str], &str); 6] = [
        (
            &["--freedom", "bogus"],
            "unknown freedom 'bogus'; expected one of ['read_only', 'write_in_repo', 'publish', 'unrestricted']",
        ),
        (&["--max-turns", "0"], "max_turns must be >= 1, got 0"),
        (
            &["--reasoning-effort", "max"],
            "unknown reasoning_effort 'max'; expected one of ['low', 'medium', 'high', 'xhigh']",
        ),
        (
            &["--network", "false"],
            "the claude backend has no network barrier of its own to raise, so network=False cannot be honoured; omit it, or use a backend whose capabilities report network_control.can_block",
        ),
        (&["--model", "-x"], "model must be at most 2048 bytes"),
        (
            &["--freedom", "bogus", "--max-turns", "0"],
            "unknown freedom 'bogus'",
        ),
    ];
    let _serial = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for (flags, text) in cases {
        let scratch = Scratch::new("launch-refuse");
        let mut args: Vec<String> = ["run", "--backend", "claude", "--repo"]
            .into_iter()
            .map(String::from)
            .chain([
                scratch.dir.display().to_string(),
                "--prompt".into(),
                "go".into(),
            ])
            .collect();
        args.extend(flags.iter().map(|f| (*f).to_owned()));
        let (code, _, stderr) = ctl(&scratch, "", &args);
        assert_eq!(code, Some(1), "{flags:?}: {stderr}");
        assert!(stderr.contains(text), "{flags:?}: {stderr}");
        assert!(!scratch.root.exists(), "a refusal leaves no root");
    }
}
