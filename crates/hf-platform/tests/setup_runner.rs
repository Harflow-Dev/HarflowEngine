#![cfg(unix)]
//! Real-process behaviour of the bounded status runner: timeouts, flooding, signal exits, launch
//! failures and descendants that keep a pipe open.
use hf_application::setup::port::RunRequest;
use hf_platform::setup::runner::{Limits, run};
use std::time::{Duration, Instant};

const LIMITS: Limits = Limits {
    cap: 4096,
    grace: Duration::from_millis(400),
};

fn request(script: &str, timeout_seconds: u64) -> RunRequest {
    RunRequest {
        argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
        cwd: None,
        stdin_null: true,
        timeout_seconds,
    }
}

#[test]
fn collects_output_and_the_exit_code() {
    let outcome = run(&request("printf out; printf err 1>&2; exit 3", 10), LIMITS);
    assert_eq!(
        (
            outcome.exit,
            outcome.stdout.as_slice(),
            outcome.stderr.as_slice()
        ),
        (Some(3), &b"out"[..], &b"err"[..])
    );
    assert!(!outcome.timed_out && !outcome.overflow && outcome.launch_error.is_none());
}

#[test]
fn a_signal_exit_is_a_negative_number() {
    let outcome = run(&request("kill -9 $$", 10), LIMITS);
    assert_eq!(outcome.exit, Some(-9));
}

#[test]
fn a_sleeper_is_killed_at_the_timeout_with_its_children() {
    let started = Instant::now();
    let outcome = run(
        &request("printf partial; /bin/sleep 30 & /bin/sleep 30", 1),
        LIMITS,
    );
    assert!(outcome.timed_out, "{outcome:?}");
    assert_eq!(outcome.exit, None);
    assert_eq!(outcome.stdout, b"partial");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn output_beyond_the_cap_is_cut_and_flagged_while_the_child_still_finishes() {
    let script = "i=0; while [ $i -lt 100 ]; do printf '%0100d' 0; i=$((i+1)); done; exit 0";
    let outcome = run(&request(script, 10), LIMITS);
    assert!(outcome.overflow);
    assert_eq!(outcome.exit, Some(0));
    assert_eq!(outcome.stdout.len(), LIMITS.cap);
}

#[test]
fn a_descendant_holding_stdout_is_killed_after_the_grace_and_output_so_far_is_kept() {
    let started = Instant::now();
    let outcome = run(&request("/bin/sleep 30 &\nprintf '[]'", 10), LIMITS);
    assert_eq!(outcome.exit, Some(0));
    assert_eq!(outcome.stdout, b"[]");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_missing_program_reports_a_python_style_launch_error() {
    let missing = RunRequest {
        argv: vec!["/nonexistent/tool".into()],
        cwd: None,
        stdin_null: true,
        timeout_seconds: 5,
    };
    let outcome = run(&missing, LIMITS);
    assert_eq!(
        outcome.launch_error.as_deref(),
        Some(
            "could not run /nonexistent/tool: [Errno 2] No such file or directory: '/nonexistent/tool'"
        )
    );
    assert_eq!(outcome.exit, None);
}

#[test]
fn a_missing_working_directory_names_the_directory() {
    let mut missing = request("exit 0", 5);
    missing.cwd = Some("/nonexistent/dir".into());
    let outcome = run(&missing, LIMITS);
    assert_eq!(
        outcome.launch_error.as_deref(),
        Some(
            "could not run /bin/sh: [Errno 2] No such file or directory: PosixPath('/nonexistent/dir')"
        )
    );
}

#[test]
fn stdin_is_closed_when_requested() {
    let outcome = run(
        &request("if read line; then exit 5; fi; exit 0", 10),
        LIMITS,
    );
    assert_eq!(outcome.exit, Some(0));
}

#[test]
fn the_working_directory_is_applied() {
    let mut here = request("pwd", 5);
    here.cwd = Some("/".into());
    assert_eq!(run(&here, LIMITS).stdout, b"/\n");
}

#[test]
fn a_descendant_that_left_the_group_and_holds_stdout_makes_the_capture_incomplete() {
    if !std::path::Path::new("/usr/bin/perl").exists() {
        return;
    }
    let script =
        "/usr/bin/perl -e 'use POSIX qw(setsid); exit 0 if fork(); setsid(); sleep 4'; printf '[]'";
    let started = Instant::now();
    let outcome = run(&request(script, 10), LIMITS);
    assert_eq!(outcome.exit, Some(0));
    assert!(outcome.capture_incomplete, "{outcome:?}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_complete_run_is_not_marked_incomplete() {
    let outcome = run(&request("printf '[]'", 10), LIMITS);
    assert!(
        !outcome.capture_incomplete
            && outcome.capture_error.is_none()
            && outcome.cleanup_error.is_none()
    );
}
