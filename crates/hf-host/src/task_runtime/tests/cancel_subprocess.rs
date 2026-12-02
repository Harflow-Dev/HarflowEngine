//! The ordinary unit-test gate runs cancellation owner cases in fresh processes to reset
//! process-local lease state. Child cases require an exact runner marker, so `--include-ignored`
//! cannot run their root-opening bodies in the parent process.
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const CASES: &[&str] = &[
    "task_runtime::tests::cancel_owner_cases::empty_cancel_poll_keeps_the_cached_envelope_valid_for_later_capture_and_finish",
    "task_runtime::tests::cancel_owner_cases::adopted_request_signals_the_original_child_once_and_finishes_cancelled",
    "task_runtime::tests::cancel_owner_cases::kill_escalation_uses_five_second_boundary_and_occurs_once",
    "task_runtime::tests::cancel_owner_cases::identity_mismatch_refusals_keep_owner_custody_until_child_exit",
    "task_runtime::tests::cancel_owner_failure_cases::failure_after_term_retains_child_and_prevents_kill_escalation",
    "task_runtime::tests::cancel_owner_failure_cases::illegal_adoption_ack_retains_without_advancing_the_owner_cache",
    "task_runtime::tests::cancel_owner_failure_cases::mismatched_adoption_envelope_retains_without_advancing_the_owner_cache",
    "task_runtime::tests::cancel_owner_failure_cases::corrupt_pending_request_read_retains_without_cancelling",
    "task_runtime::tests::cancel_owner_failure_cases::failed_atomic_adoption_retains_without_publishing_cancel",
    "task_runtime::tests::owner_cases::adoption_then_natural_exit_before_signal_is_cancelled_without_signal",
    "task_runtime::tests::owner_cases::request_after_owner_observed_exit_loses_and_remains_unadopted",
    "task_runtime::tests::writer_cases::empty_cancel_polls_leave_writer_healthy_then_adoption_preserves_result_summary",
    "task_runtime::tests::control_busy::control_write_retries_busy_before_open_and_request_with_one_deadline",
    "task_runtime::tests::writer_owner_loss::clean_owner_eof_after_ack_closes_descriptors_before_hold",
    "task_runtime::tests::writer_owner_loss::prepared_writer_exits_cleanly_on_eof_without_creating_a_task",
    "task_runtime::tests::writer_owner_loss::owner_loss_before_parent_validation_retains_the_buffered_command",
    "task_runtime::tests::writer_owner_loss::owner_loss_during_ack_send_retains_without_an_acknowledgement",
    "task_runtime::tests::writer_owner_loss::partial_frame_eof_retains_the_poisoned_writer",
    "task_runtime::tests::writer_owner_loss::poisoned_writer_does_not_use_the_clean_eof_boundary",
    "task_runtime::tests::writer_cases::append_uncertainty_never_becomes_terminal_fact",
    "task_runtime::tests::writer_owner_loss::unpublished_raw_bytes_refuse_the_clean_eof_boundary_without_prior_poison",
    "task_runtime::tests::survivor_cancel_cases::discovery_precedes_term_and_the_publication_follows_it",
    "task_runtime::tests::survivor_cancel_cases::skipped_publication_does_not_delay_term_or_kill",
    "task_runtime::tests::survivor_cancel_cases::fatal_publication_after_term_keeps_custody_and_sends_no_kill",
    "task_runtime::tests::survivor_cancel_cases::adoption_followed_by_natural_exit_discovers_nothing",
    "task_runtime::tests::survivor_cancel_cases::exit_during_the_signal_stops_discovery_for_good",
    "task_runtime::tests::survivor_control_cases::cancel_reporting_read_is_guarded_and_never_fails_the_committed_cancel",
    "task_runtime::tests::survivor_marker_cases::an_unrecordable_marker_still_flushes_the_pending_archive_before_the_terminal",
    "task_runtime::tests::survivor_marker_cases::a_fatal_marker_acknowledgement_retains_the_owner_and_publishes_no_terminal",
    "task_runtime::tests::survivor_cancel_cases::cancel_time_discovery_defers_the_periodic_scan",
    "task_runtime::tests::survivor_owner_cases::marker_is_recorded_once_between_the_last_discovery_and_the_terminal_publication",
    "task_runtime::tests::survivor_owner_cases::zero_item_archive_is_created_for_the_marker_when_nothing_was_discovered",
    "task_runtime::tests::survivor_owner_cases::skipped_marker_acknowledgement_never_blocks_the_terminal",
    "task_runtime::tests::survivor_owner_cases::a_pending_archive_is_flushed_by_the_marker_exchange",
    "task_runtime::tests::survivor_owner_cases::an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent",
    "task_runtime::tests::survivor_owner_cases::an_exit_seen_before_the_first_scan_never_discovers",
    "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_reads_and_cancels_validly_then_completes",
    "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_stays_valid_when_the_terminal_publication_fails",
    "task_runtime::tests::survivor_pipe_cases::pipe_holding_descendant_is_reported_running_then_terminates_with_the_marker",
    "task_runtime::tests::survivor_pipe_cases::skipped_final_write_with_a_recorded_live_descendant_reports_it_present_but_unrecorded",
];
pub(super) const CHILD_CASE_ENV: &str = "HARFLOW_CANCEL_TEST_CASE";
const LARGE_OUTPUT_HELPER: &str = "task_runtime::tests::cancel_subprocess::large_output_helper";
const DESCRIPTOR_HELPER: &str =
    "task_runtime::tests::cancel_subprocess::inherited_descriptor_helper";
const DESCRIPTOR_HOLDER: &str = "task_runtime::tests::cancel_subprocess::descriptor_holder_helper";
const HOLDER_MODE: &str = "HARFLOW_CANCEL_TEST_DESCRIPTOR_HOLDER";
const HOLDER_READY_FILE: &str = "HARFLOW_CANCEL_TEST_DESCRIPTOR_READY_FILE";
const HOLDER_RELEASE_FILE: &str = "HARFLOW_CANCEL_TEST_DESCRIPTOR_RELEASE_FILE";
static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let parent = std::env::temp_dir();
        for _ in 0..16 {
            let path = parent.join(format!(
                "harflow-cancel-subprocess-{}-{}",
                std::process::id(),
                NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!(
                    "could not create subprocess scratch {}: {error}",
                    path.display()
                ),
            }
        }
        panic!("could not allocate a unique subprocess scratch directory");
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ChildOutput {
    status: ExitStatus,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

struct ChildCleanup(Option<Child>);
impl ChildCleanup {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }
    fn wait_bounded(mut self, timeout: Duration, case: &str) -> (ExitStatus, bool) {
        wait_bounded(self.0.take().unwrap(), timeout, case)
    }
}
impl Drop for ChildCleanup {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn require_case(expected: &str) {
    assert_eq!(
        std::env::var(CHILD_CASE_ENV).ok().as_deref(),
        Some(expected),
        "cancellation owner cases must run only through the isolated subprocess runner"
    );
}

fn run_case(executable: &Path, case: &str, scratch: &Scratch, timeout: Duration) -> ChildOutput {
    let stdout_path = scratch.path().join("stdout.log");
    let stderr_path = scratch.path().join("stderr.log");
    let child = Command::new(executable)
        .args([
            "--ignored",
            "--exact",
            case,
            "--nocapture",
            "--test-threads=2",
        ])
        .env(CHILD_CASE_ENV, case)
        .stdout(Stdio::from(
            File::create(&stdout_path).expect("create child stdout log"),
        ))
        .stderr(Stdio::from(
            File::create(&stderr_path).expect("create child stderr log"),
        ))
        .spawn()
        .unwrap_or_else(|error| panic!("could not start isolated {case}: {error}"));
    let (status, timed_out) = wait_bounded(child, timeout, case);
    ChildOutput {
        status,
        timed_out,
        stdout: fs::read_to_string(stdout_path).unwrap_or_default(),
        stderr: fs::read_to_string(stderr_path).unwrap_or_default(),
    }
}

fn wait_bounded(mut child: Child, timeout: Duration, case: &str) -> (ExitStatus, bool) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (status, false),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                return (
                    child
                        .wait()
                        .unwrap_or_else(|error| panic!("could not reap timed out {case}: {error}")),
                    true,
                );
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("could not wait for isolated {case}: {error}");
            }
        }
    }
}

fn assert_child_succeeded(case: &str, output: &ChildOutput) {
    assert!(
        !output.timed_out && output.status.success() && output.stdout.contains("running 1 test"),
        "isolated {case}: timed_out={}, status={}\nstdout:\n{}\nstderr:\n{}",
        output.timed_out,
        output.status,
        output.stdout,
        output.stderr
    );
}

struct HolderRelease(PathBuf);
impl Drop for HolderRelease {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, b"release");
    }
}

fn wait_for_file(path: &Path, timeout: Duration, what: &str) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}: {}", path.display());
}

fn verify_file_output_handling(executable: &Path) {
    let scratch = Scratch::new();
    let large = run_case(
        executable,
        LARGE_OUTPUT_HELPER,
        &scratch,
        Duration::from_secs(5),
    );
    assert_child_succeeded(LARGE_OUTPUT_HELPER, &large);
    assert!(
        large.stdout.len() > 128 * 1024,
        "large child output was captured"
    );

    let ready = scratch.path().join("descriptor-holder.ready");
    let release = scratch.path().join("descriptor-holder.release");
    let _release = HolderRelease(release.clone());
    let stdout = File::create(scratch.path().join("descriptor.log")).unwrap();
    let stderr = File::create(scratch.path().join("descriptor.err")).unwrap();
    let mut holder = ChildCleanup::new(
        Command::new(executable)
            .args([
                "--ignored",
                "--exact",
                DESCRIPTOR_HOLDER,
                "--nocapture",
                "--test-threads=2",
            ])
            .env(HOLDER_MODE, "1")
            .env(HOLDER_READY_FILE, &ready)
            .env(HOLDER_RELEASE_FILE, &release)
            .env(CHILD_CASE_ENV, DESCRIPTOR_HOLDER)
            .stdout(Stdio::from(stdout.try_clone().unwrap()))
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .expect("start descriptor holder"),
    );
    wait_for_file(
        &ready,
        Duration::from_secs(5),
        "descriptor holder readiness",
    );

    let target = ChildCleanup::new(
        Command::new(executable)
            .args([
                "--ignored",
                "--exact",
                DESCRIPTOR_HELPER,
                "--nocapture",
                "--test-threads=2",
            ])
            .env(CHILD_CASE_ENV, DESCRIPTOR_HELPER)
            .stdout(Stdio::from(stdout.try_clone().unwrap()))
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .expect("start target test helper"),
    );
    let (status, timed_out) = target.wait_bounded(Duration::from_secs(5), DESCRIPTOR_HELPER);
    assert!(
        !timed_out,
        "target exits while holder retains shared output descriptors"
    );
    assert!(
        status.success(),
        "descriptor target helper failed: {status}"
    );
    assert!(
        !release.exists() && holder.0.as_mut().unwrap().try_wait().unwrap().is_none(),
        "holder remains gated and keeps its descriptors after the target exits"
    );
    fs::write(&release, b"release").expect("release descriptor holder");
    let (holder_status, holder_timed_out) =
        holder.wait_bounded(Duration::from_secs(3), DESCRIPTOR_HOLDER);
    assert!(
        !holder_timed_out,
        "holder exits after the release handshake"
    );
    assert!(
        holder_status.success(),
        "descriptor holder failed: {holder_status}"
    );
}

#[test]
fn cancellation_owner_cases_run_in_fresh_processes() {
    let _serial = super::serial_case();
    let executable = std::env::current_exe().expect("test executable path");
    verify_file_output_handling(&executable);
    let mut failures = Vec::new();
    for case in CASES {
        let scratch = Scratch::new();
        let output = run_case(&executable, case, &scratch, Duration::from_secs(60));
        if output.timed_out || !output.status.success() || !output.stdout.contains("running 1 test")
        {
            failures.push(format!(
                "{case}: timed_out={}, status={}\nstdout:\n{}\nstderr:\n{}",
                output.timed_out, output.status, output.stdout, output.stderr
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "isolated cancellation cases failed:\n{}",
        failures.join("\n\n")
    );
}

#[test]
#[ignore = "output capture fixture for cancellation subprocess runner"]
fn large_output_helper() {
    require_case(LARGE_OUTPUT_HELPER);
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&vec![b'x'; 256 * 1024]).unwrap();
}

#[test]
#[ignore = "output capture fixture for cancellation subprocess runner"]
fn inherited_descriptor_helper() {
    require_case(DESCRIPTOR_HELPER);
}

#[test]
#[ignore = "output capture fixture for cancellation subprocess runner"]
fn descriptor_holder_helper() {
    require_case(DESCRIPTOR_HOLDER);
    if std::env::var_os(HOLDER_MODE).is_none() {
        return;
    }
    let ready = std::env::var_os(HOLDER_READY_FILE).expect("holder ready path");
    let release = std::env::var_os(HOLDER_RELEASE_FILE).expect("holder release path");
    fs::write(ready, b"ready").expect("signal holder readiness");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !Path::new(&release).exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
}
