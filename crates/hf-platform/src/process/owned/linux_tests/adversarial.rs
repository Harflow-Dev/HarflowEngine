use super::*;
use crate::process::spawn;
pub(super) fn case_late_descriptor() {
    let fixture = Fixture::new();
    spawn::AFTER_AUDIT.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(|| {
            let file = std::fs::File::open("/dev/null").unwrap();
            let high = rustix::io::fcntl_dupfd_cloexec(file.as_fd(), 256).unwrap();
            rustix::io::fcntl_setfd(&high, rustix::io::FdFlags::empty()).unwrap();
            NEWCOMER.with(|slot| *slot.borrow_mut() = Some(high));
        }));
    });
    let result = RetainedOwnedChild::spawn(
        fixture.spec("normal", "late-fd"),
        &LinuxIdentity,
        Instant::now() + Duration::from_secs(2),
    );
    NEWCOMER.with(|slot| drop(slot.borrow_mut().take()));
    let mut child = ChildGuard(result.unwrap());
    let (out, _) = finish(&mut child);
    let descriptors: Vec<_> = out
        .lines()
        .filter_map(|line| line.strip_prefix("fd="))
        .collect();
    assert_eq!(
        descriptors.len(),
        3,
        "descriptor added after audit escaped closefrom: {descriptors:?}"
    );
}

pub(super) fn case_executable_replacement() {
    let fixture = Fixture::new();
    let replacement_source = fixture.root.join("replacement.c");
    let replacement = fixture.root.join("replacement");
    fs::write(
        &replacement_source,
        FIXTURE.replace("binary=original", "binary=replacement"),
    )
    .unwrap();
    assert!(
        Command::new("cc")
            .args(["-std=gnu11", "-O2", "-Wall", "-Werror"])
            .arg(replacement_source)
            .arg("-o")
            .arg(&replacement)
            .status()
            .unwrap()
            .success()
    );
    let original = fixture.root.join("retained-executable");
    let old = fixture.executable.clone();
    spawn::AFTER_AUDIT.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            fs::rename(&old, &original).unwrap();
            fs::rename(&replacement, &old).unwrap();
        }));
    });
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("normal", "pinned-exec"),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    let (out, _) = finish(&mut child);
    assert!(
        out.contains("binary=original\n"),
        "replacement executable ran: {out}"
    );
}

pub(super) fn case_cwd_replacement() {
    let fixture = Fixture::new();
    let moved = fixture.root.join("retained-cwd");
    let old = fixture.dir.clone();
    let replacement = fixture.dir.clone();
    spawn::AFTER_AUDIT.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            fs::rename(&old, &moved).unwrap();
            fs::create_dir(&replacement).unwrap();
            fs::write(replacement.join("cwd-identity"), "replacement\n").unwrap();
        }));
    });
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("normal", "pinned-cwd"),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    let (out, _) = finish(&mut child);
    assert!(
        out.contains("cwd-marker=original\n"),
        "replacement cwd was selected: {out}"
    );
    assert!(!out.contains("cwd-marker=replacement\n"));
}

pub(super) fn case_signal_state() {
    let fixture = Fixture::new();
    let mut blocked = nix::sys::signal::SigSet::empty();
    blocked.add(nix::sys::signal::Signal::SIGUSR1);
    nix::sys::signal::pthread_sigmask(
        nix::sys::signal::SigmaskHow::SIG_BLOCK,
        Some(&blocked),
        None,
    )
    .unwrap();
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("normal", "signal-state"),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    nix::sys::signal::pthread_sigmask(
        nix::sys::signal::SigmaskHow::SIG_UNBLOCK,
        Some(&blocked),
        None,
    )
    .unwrap();
    let (out, _) = finish(&mut child);
    assert!(
        out.contains("sigterm-default=1\n"),
        "ignored TERM disposition leaked: {out}"
    );
    assert!(
        out.contains("sigusr1-blocked=0\n"),
        "blocked signal mask leaked: {out}"
    );
}

pub(super) fn case_refuses_non_cloexec_descriptors() {
    let fixture = Fixture::new();
    let source = fs::File::open("/dev/null").unwrap();
    for floor in [3, 256] {
        let fd = rustix::io::fcntl_dupfd_cloexec(source.as_fd(), floor).unwrap();
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).unwrap();
        let result = RetainedOwnedChild::spawn(
            fixture.spec("normal", "unexpected-fd"),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        );
        assert!(
            result.is_err(),
            "accepted non-CLOEXEC descriptor at {floor}"
        );
        let error = result.err().expect("refusal error");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        drop(fd);
    }
}

pub(super) fn case_refuses_script_and_fifo_without_blocking() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let script = fixture.root.join("script");
    fs::write(&script, b"#!/bin/sh\nexit 0\n# Retained spawn fixture\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let script_result = RetainedOwnedChild::spawn(
        SpawnSpec {
            executable: script,
            ..fixture.spec("normal", "script")
        },
        &LinuxIdentity,
        Instant::now() + Duration::from_secs(2),
    );
    assert!(script_result.is_err(), "accepted an interpreter script");
    let script_error = script_result.err().expect("script refusal");
    assert_eq!(script_error.kind(), std::io::ErrorKind::InvalidInput);

    let fifo = fixture.root.join("fifo");
    nix::unistd::mkfifo(
        &fifo,
        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
    )
    .unwrap();
    let fifo_result = RetainedOwnedChild::spawn(
        SpawnSpec {
            executable: fifo,
            ..fixture.spec("normal", "fifo")
        },
        &LinuxIdentity,
        Instant::now() + Duration::from_secs(2),
    );
    assert!(fifo_result.is_err(), "accepted a FIFO as an executable");
    let fifo_error = fifo_result.err().expect("FIFO refusal");
    assert_eq!(fifo_error.kind(), std::io::ErrorKind::InvalidInput);
}

pub(super) fn case_late_deadline_retains_and_reaps_positive_pid() {
    struct SlowIdentity;
    impl hf_application::process::IdentityPort for SlowIdentity {
        fn identity(&self, _: u32) -> Option<hf_domain::process::ProcessIdentity> {
            std::thread::sleep(Duration::from_millis(2200));
            None
        }
        fn observe(
            &self,
            _: &hf_domain::process::ProcessIdentity,
        ) -> hf_domain::process::IdentityObservation {
            hf_domain::process::IdentityObservation::Unknown
        }
    }
    let fixture = Fixture::new();
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("hold", ""),
            &SlowIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    assert!(child.pid() > 0);
    assert_eq!(child.initialization(), SpawnInitialization::DeadlineExpired);
    let pid = nix::unistd::Pid::from_raw(child.pid() as i32);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match nix::sys::wait::waitpid(
            pid,
            Some(nix::sys::wait::WaitPidFlag::WNOHANG | nix::sys::wait::WaitPidFlag::WUNTRACED),
        ) {
            Ok(nix::sys::wait::WaitStatus::Stopped(_, _)) => break,
            Ok(_) | Err(nix::errno::Errno::EINTR) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1))
            }
            other => panic!("late-qualified child was not retained stopped: {other:?}"),
        }
    }
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGCONT).unwrap();
    assert_eq!(
        child
            .wait_exit_until(Instant::now() + Duration::from_secs(2), || false)
            .unwrap(),
        WaitOutcome::Exited(hf_domain::process::ProcessExit::Code(0))
    );
}

pub(super) fn case_closed_stdio() {
    let fixture = Fixture::new();
    let report = fixture.dir.join("closed-stdio-result");
    let mut process = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process::owned::linux_tests::adversarial::closed_stdio_child_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HF_CLOSED_STDIO_MODE", "1")
        .env("HF_CLOSED_STDIO_EXECUTABLE", &fixture.executable)
        .env("HF_CLOSED_STDIO_CWD", &fixture.dir)
        .env("HF_CLOSED_STDIO_REPORT", &report)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match process.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            None => {
                let _ = process.kill();
                let _ = process.wait();
                panic!("closed-stdio fixture exceeded its bound");
            }
        }
    };
    assert!(status.success());
    let output = fs::read_to_string(report).unwrap();
    assert!(
        output.contains("cwd="),
        "spawn failed with parent descriptors closed: {output}"
    );
    assert!(output.contains("arg1=closed-parent-stdio\n"));
}

#[test]
fn closed_stdio_child_fixture() {
    if std::env::var_os("HF_CLOSED_STDIO_MODE").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    for fd in 0..=2 {
        nix::unistd::close(fd).unwrap();
    }
    let executable = PathBuf::from(std::env::var_os("HF_CLOSED_STDIO_EXECUTABLE").unwrap());
    let cwd = PathBuf::from(std::env::var_os("HF_CLOSED_STDIO_CWD").unwrap());
    let report = PathBuf::from(std::env::var_os("HF_CLOSED_STDIO_REPORT").unwrap());
    let spec = SpawnSpec {
        executable,
        cwd,
        args: vec!["normal".into(), "closed-parent-stdio".into()],
        environment: vec![("PATH".into(), "/usr/bin:/bin".into())],
        capture_limit: 32768,
    };
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            spec,
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    let (out, err) = finish(&mut child);
    fs::write(report, format!("{out}{err}")).unwrap();
}
