//! Real-process tests against the system `/proc`; Linux only.
use super::{LinuxIdentity, ProcProcessView, current_parent_identity};
use hf_application::{ctl::task_reads::ProcessViewPort, process::IdentityPort};
use hf_domain::{
    ctl::caller::PidObservation,
    process::{IdentityObservation, ProcessIdentity},
};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// A spawned `sleep` that is killed and reaped on drop, even when a test panics.
struct Sleeper(Child);

impl Sleeper {
    fn spawn() -> Self {
        Self(
            Command::new("sleep")
                .arg("60")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The parent pid read independently of the module under test.
fn parent_of(pid: u32) -> u32 {
    let bytes = std::fs::read(format!("/proc/{pid}/stat")).unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (_, rest) = text.rsplit_once(')').unwrap();
    rest.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn spawned_child_identity_equals_the_view_observation() {
    let child = Sleeper::spawn();
    let identity = LinuxIdentity.identity(child.pid()).expect("identity");
    assert_eq!(identity.pid(), child.pid());
    assert_eq!(
        ProcProcessView::system().observe(child.pid()),
        PidObservation::Present(identity.clone())
    );
    assert_eq!(
        LinuxIdentity.observe(&identity),
        IdentityObservation::Matching
    );
    assert_eq!(LinuxIdentity.identity(child.pid()), Some(identity));
}

#[test]
fn killed_unreaped_child_is_a_zombie_with_a_matching_identity() {
    let mut child = Sleeper::spawn();
    let pid = child.pid();
    let identity = LinuxIdentity.identity(pid).expect("identity");
    child.0.kill().unwrap();
    let view = ProcProcessView::system();
    let until = Instant::now() + Duration::from_secs(10);
    while view.observe(pid) != PidObservation::Zombie {
        assert!(Instant::now() < until, "child never became a zombie");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(LinuxIdentity.identity(pid), Some(identity.clone()));
    assert_eq!(
        LinuxIdentity.observe(&identity),
        IdentityObservation::Matching
    );

    child.0.wait().unwrap();
    // The pid is gone, or was reused by another process; never the same process.
    assert_ne!(
        LinuxIdentity.observe(&identity),
        IdentityObservation::Matching
    );
    assert_ne!(
        view.observe(pid),
        PidObservation::Present(identity),
        "a reaped child must not look present"
    );
}

#[test]
fn a_pid_that_cannot_exist_is_dead_under_the_real_boot_id() {
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let ghost = ProcessIdentity::new(i32::MAX as u32, 1, 0, boot.trim().to_owned()).unwrap();
    assert_eq!(LinuxIdentity.observe(&ghost), IdentityObservation::Dead);
}

#[test]
fn own_identity_is_stable_and_matches() {
    let me = std::process::id();
    let first = LinuxIdentity.identity(me).expect("own identity");
    assert_eq!(LinuxIdentity.identity(me), Some(first.clone()));
    assert_eq!(LinuxIdentity.observe(&first), IdentityObservation::Matching);
}

#[test]
fn parent_identity_matches_the_parent_pid_or_is_refused_for_init() {
    let ppid = nix::unistd::getppid().as_raw();
    match current_parent_identity() {
        Some(identity) => {
            assert_eq!(identity.pid() as i32, ppid);
            assert_eq!(LinuxIdentity.identity(identity.pid()), Some(identity));
        }
        None => assert!(
            ppid <= 1,
            "a readable parent above init must have an identity"
        ),
    }
}

#[test]
fn system_view_succeeds_and_ancestors_match_a_proc_walk() {
    let view = ProcProcessView::system()
        .view(Instant::now() + Duration::from_secs(10))
        .expect("the view succeeds without hidepid");
    let me = std::process::id();
    assert_eq!(view.pid, me);
    assert_eq!(
        view.session,
        i64::from(nix::unistd::getsid(None).unwrap().as_raw())
    );
    let mut expected = Vec::new();
    let mut current = me;
    loop {
        let parent = parent_of(current);
        if parent <= 1 {
            break;
        }
        expected.push(parent);
        current = parent;
    }
    assert_eq!(view.ancestors, expected);
}
