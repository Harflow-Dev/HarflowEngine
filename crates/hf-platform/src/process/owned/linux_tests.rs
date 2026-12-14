use super::*;
use crate::process::{LinuxIdentity, StdinSource};
#[path = "linux_tests/adversarial.rs"]
mod adversarial;
#[path = "linux_tests/behavior.rs"]
mod behavior;
#[path = "linux_tests/support.rs"]
mod support;
use std::{
    fs,
    ops::{Deref, DerefMut},
    os::fd::AsFd,
    path::PathBuf,
    process::Command,
    time::Duration,
};
use support::*;
thread_local! {
    static NEWCOMER: std::cell::RefCell<Option<std::os::fd::OwnedFd>> = const { std::cell::RefCell::new(None) };
}

fn isolated_log(case: &str) -> fs::File {
    use std::os::unix::fs::OpenOptionsExt;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "hf-linux-case-{}-{case}-{nonce}.log",
        std::process::id()
    ));
    let log = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    fs::remove_file(path).unwrap();
    log
}
fn failure_output(log: &mut fs::File) -> String {
    use std::io::{Read, Seek};
    let mut bytes = Vec::new();
    if let Err(error) = log
        .rewind()
        .and_then(|()| log.take(16_384).read_to_end(&mut bytes))
    {
        return format!("could not read isolated fixture output: {error}");
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn run_isolated(case: &str) {
    let test_binary = std::env::current_exe().unwrap();
    let launcher = Fixture::new();
    let mut log = isolated_log(case);
    let mut process = Command::new(&launcher.executable)
        .arg("launch-test")
        .arg(test_binary)
        .args([
            "--exact",
            "process::owned::linux_tests::isolated_case_entry",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HF_LINUX_CASE", case)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log.try_clone().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match process.try_wait().unwrap() {
            Some(status) => {
                assert!(
                    status.success(),
                    "isolated Linux spawn case {case} failed ({status}); first 16384 output bytes:\n{}",
                    failure_output(&mut log)
                );
                break;
            }
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            None => {
                let _ = process.kill();
                let _ = process.wait();
                panic!(
                    "isolated Linux spawn case {case} exceeded its bound; first 16384 output bytes:\n{}",
                    failure_output(&mut log)
                );
            }
        }
    }
}

#[test]
fn native_spawn_pins_cwd_and_passes_argv_environment_with_exact_stdio_only() {
    run_isolated("native");
}
#[test]
fn null_stdin_has_no_parent_pipe_and_piped_stdin_delivers_bytes() {
    run_isolated("stdin");
}
#[test]
fn post_spawn_unknown_identity_retains_wait_and_reap_custody() {
    run_isolated("unknown");
}
#[test]
fn descriptor_opened_after_audit_is_still_closed_in_exec_child() {
    run_isolated("late-fd");
}
#[test]
fn executable_path_replacement_after_pin_executes_the_retained_inode() {
    run_isolated("exec-replacement");
}
#[test]
fn cwd_path_replacement_after_pin_keeps_the_original_directory() {
    run_isolated("cwd-replacement");
}
#[test]
fn signal_defaults_and_mask_are_installed_for_the_child() {
    run_isolated("signal-state");
}
#[test]
fn non_cloexec_descriptors_are_refused_at_low_and_high_numbers() {
    run_isolated("bad-fds");
}
#[test]
fn scripts_and_fifos_are_refused_without_blocking() {
    run_isolated("script-fifo");
}
#[test]
fn late_deadline_retains_a_positive_pid_for_reaping() {
    run_isolated("late-deadline");
}
#[test]
fn parent_closed_stdio_is_normalized_before_spawn() {
    run_isolated("closed-stdio");
}

#[test]
fn isolated_case_entry() {
    let Some(case) = std::env::var_os("HF_LINUX_CASE") else {
        return;
    };
    match case.to_str().unwrap() {
        "native" => behavior::case_native_spawn(),
        "stdin" => behavior::case_stdin_and_group(),
        "unknown" => behavior::case_unknown_identity_custody(),
        "late-fd" => adversarial::case_late_descriptor(),
        "exec-replacement" => adversarial::case_executable_replacement(),
        "cwd-replacement" => adversarial::case_cwd_replacement(),
        "signal-state" => adversarial::case_signal_state(),
        "bad-fds" => adversarial::case_refuses_non_cloexec_descriptors(),
        "script-fifo" => adversarial::case_refuses_script_and_fifo_without_blocking(),
        "late-deadline" => adversarial::case_late_deadline_retains_and_reaps_positive_pid(),
        "closed-stdio" => adversarial::case_closed_stdio(),
        other => panic!("unknown isolated test case {other}"),
    }
}
