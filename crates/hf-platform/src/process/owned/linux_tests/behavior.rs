use super::*;
pub(super) fn case_native_spawn() {
    let fixture = Fixture::new();
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("normal", "argv-token"),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    let child_pid = child.pid();
    let (out, err) = finish(&mut child);
    assert!(err.is_empty());
    assert!(out.contains(&format!("cwd={}\n", fixture.dir.display())));
    assert!(out.contains("arg1=argv-token\n"));
    assert!(out.contains("env=explicit-value\n"));
    assert!(
        out.contains(&format!("group={child_pid}\n")),
        "fresh spawn did not create its own group: {out}"
    );
    let descriptors: Vec<_> = out
        .lines()
        .filter_map(|line| line.strip_prefix("fd="))
        .collect();
    assert_eq!(
        descriptors.len(),
        3,
        "child inherited unexpected descriptors: {descriptors:?}"
    );
    for expected in ["0:pipe:", "1:pipe:", "2:pipe:"] {
        assert!(
            descriptors.iter().any(|entry| entry.starts_with(expected)),
            "missing {expected}: {descriptors:?}"
        );
    }
}

pub(super) fn case_stdin_and_group() {
    let fixture = Fixture::new();
    let mut child = ChildGuard(
        RetainedOwnedChild::spawn_in_owner_group_with_stdin(
            fixture.spec("stdin", ""),
            StdinSource::Null,
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    let (out, _) = finish(&mut child);
    assert!(out.contains("stdin=\n"));
    assert!(
        out.lines().any(|line| line.starts_with("fd=0:/dev/null")),
        "null stdin was not installed: {out}"
    );
    assert!(
        out.contains(&format!("group={}\n", nix::unistd::getpgrp().as_raw())),
        "owner-group spawn did not inherit the caller group: {out}"
    );

    let mut child = ChildGuard(
        RetainedOwnedChild::spawn(
            fixture.spec("stdin", ""),
            &LinuxIdentity,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    child
        .write_stdin(b"pipe-token", Instant::now() + Duration::from_secs(1))
        .unwrap();
    let (out, _) = finish(&mut child);
    assert!(out.contains("stdin=pipe-token\n"));
}

pub(super) fn case_unknown_identity_custody() {
    struct Unknown;
    impl hf_application::process::IdentityPort for Unknown {
        fn identity(&self, _: u32) -> Option<hf_domain::process::ProcessIdentity> {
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
            &Unknown,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap(),
    );
    assert_eq!(child.initialization(), SpawnInitialization::UnknownIdentity);
    assert!(child.pid() > 0);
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
            other => panic!("child did not reach a confirmed stopped state: {other:?}"),
        }
    }
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGCONT).unwrap();
    assert_eq!(
        child
            .wait_exit_until(Instant::now() + Duration::from_secs(2), || false)
            .unwrap(),
        WaitOutcome::Exited(hf_domain::process::ProcessExit::Code(0))
    );
    assert_eq!(
        child.try_wait().unwrap(),
        hf_domain::process::ProcessExit::Code(0)
    );
}
