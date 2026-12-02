#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The discovery's truncation flag: set only when a qualifying descendant exists beyond the
//! 32 retained. Descendants are `cat` processes that read the root's stdin and leave when it
//! closes; nothing is signalled.
use hf_domain::process::ProcessExit;
use hf_platform::process::{
    Discovery, MacIdentity, RetainedOwnedChild, SpawnSpec, SurvivorDiscovery,
};
use std::{
    ffi::OsString,
    time::{Duration, Instant},
};

fn root_with(count: usize) -> RetainedOwnedChild {
    let script =
        format!("i=0; while [ $i -lt {count} ]; do cat <&0 >/dev/null & i=$((i+1)); done; wait");
    let spec = SpawnSpec {
        executable: "/bin/sh".into(),
        cwd: std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap(),
        args: vec![OsString::from("-c"), OsString::from(script)],
        environment: Vec::new(),
        capture_limit: 0,
    };
    RetainedOwnedChild::spawn(spec, &MacIdentity, Instant::now() + Duration::from_secs(5)).unwrap()
}

/// Discovers until `ready` accepts the result, within a generous bound.
fn discover_until(child: &mut RetainedOwnedChild, ready: impl Fn(&Discovery) -> bool) -> Discovery {
    let mut discovery = SurvivorDiscovery::default();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let found = discovery
            .discover_live(child, Instant::now() + Duration::from_secs(5))
            .unwrap()
            .expect("the root is live");
        if ready(&found) {
            return found;
        }
        assert!(
            Instant::now() < end,
            "never reached the expected state: {found:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn release(mut child: RetainedOwnedChild) {
    child.close_stdin();
    let end = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap() == ProcessExit::Unobserved {
        assert!(
            Instant::now() < end,
            "the root did not leave when its input closed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn exactly_the_retained_maximum_of_descendants_is_not_truncated() {
    let mut child = root_with(32);
    let found = discover_until(&mut child, |d| d.items.len() == 32);
    assert!(!found.truncated, "{found:?}");
    // `incomplete` follows the 25 ms budget of the table helper and says nothing of the limit.
    release(child);
}

#[test]
fn a_further_qualifying_descendant_beyond_the_retained_maximum_sets_truncated() {
    let mut child = root_with(33);
    let found = discover_until(&mut child, |d| d.truncated);
    assert_eq!(found.items.len(), 32);
    release(child);
}

#[test]
fn few_descendants_are_not_truncated() {
    let mut child = root_with(3);
    let found = discover_until(&mut child, |d| d.items.len() == 3);
    assert!(!found.truncated, "{found:?}");
    release(child);
}
