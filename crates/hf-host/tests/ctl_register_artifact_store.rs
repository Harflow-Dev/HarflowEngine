#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `harflow-ctl register-artifact` against stores in unusual states: the 100-item cap, a
//! finished or damaged task or manifest, rejected paths, concurrent identical requests and a
//! stdout that fails after the commit.
mod ctl_register_support;
use ctl_register_support::{
    Ran, Scratch, TASK, deadline, filler, fixture_artifact, items, register, seed, seed_self,
    task_id,
};
use std::{os::unix::fs::symlink, process::Command};

fn failure(ran: &Ran) -> String {
    ran.stderr
        .trim_end()
        .strip_prefix("harflow-ctl: error: ")
        .unwrap_or(&ran.stderr)
        .to_owned()
}

#[test]
fn at_the_cap_a_duplicate_succeeds_and_a_new_item_is_refused() {
    let scratch = Scratch::new("cap");
    let store = seed_self(&scratch);
    let first = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(first.code, 0, "{first:?}");
    let mut rows = vec![fixture_artifact(&items(&scratch)[0])];
    rows.extend((1..100).map(filler));
    store
        .replace_artifacts_fixture(&task_id(TASK), true, &rows, deadline())
        .unwrap();
    let duplicate = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(
        (duplicate.code, duplicate.stdout.as_str()),
        (0, first.stdout.as_str())
    );
    assert_eq!(items(&scratch).len(), 100);
    let changed = register(&scratch, "out/a.txt", &["--note", "new"], &[]);
    assert_eq!(
        (changed.code, failure(&changed).as_str()),
        (1, "Task artifact limit reached")
    );
    assert_eq!(items(&scratch).len(), 100);
}

#[test]
fn a_task_whose_status_is_terminal_without_an_exit_code_is_no_longer_running() {
    let scratch = Scratch::new("finishing");
    let _store = seed(&scratch, "completed", None, std::process::id());
    let ran = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(
        (ran.code, failure(&ran).as_str()),
        (1, "Artifact owner is no longer running")
    );
    assert!(items(&scratch).is_empty());
}

#[test]
fn a_task_that_finished_with_an_exit_code_is_not_a_caller() {
    let scratch = Scratch::new("finished");
    let _store = seed(&scratch, "completed", Some(0), std::process::id());
    let ran = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(
        (ran.code, failure(&ran).as_str()),
        (1, "Artifact registration requires a verified task caller")
    );
}

#[test]
fn a_corrupt_manifest_header_is_unavailable() {
    let scratch = Scratch::new("corrupt");
    let store = seed_self(&scratch);
    store
        .replace_artifacts_fixture(&task_id(TASK), false, &[], deadline())
        .unwrap();
    let ran = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(
        (ran.code, failure(&ran).as_str()),
        (1, "Artifact manifest is unavailable")
    );
    assert!(items(&scratch).is_empty());
}

#[test]
fn rejected_paths_use_the_reference_messages_and_register_nothing() {
    let scratch = Scratch::new("paths");
    let _store = seed_self(&scratch);
    let outside = scratch.base.join("outside.txt");
    std::fs::write(&outside, b"x").unwrap();
    symlink(&outside, scratch.base.join("repo/escape.txt")).unwrap();
    std::fs::create_dir_all(scratch.base.join("repo/.git")).unwrap();
    std::fs::write(scratch.base.join("repo/.git/config"), b"x").unwrap();
    let missing = format!("{}/repo/out/none.txt", scratch.base.display());
    let cases = [
        (
            outside.to_str().unwrap().to_owned(),
            "Artifact path has no valid covering task authority".to_owned(),
        ),
        (
            "escape.txt".into(),
            "Artifact path has no valid covering task authority".into(),
        ),
        (
            "../outside.txt".into(),
            "Artifact path has no valid covering task authority".into(),
        ),
        (
            "out".into(),
            "Artifact must be an existing regular file".into(),
        ),
        (
            ".git/config".into(),
            "Artifact is in protected bridge or backend state".into(),
        ),
        (
            "out/none.txt".into(),
            format!("[Errno 2] No such file or directory: '{missing}'"),
        ),
    ];
    for (path, message) in cases {
        let ran = register(&scratch, &path, &[], &[]);
        assert_eq!((ran.code, failure(&ran)), (1, message), "{path}");
        assert_eq!(ran.stdout, "");
    }
    assert!(items(&scratch).is_empty());
}

#[test]
fn concurrent_identical_requests_store_one_item() {
    let scratch = Scratch::new("concurrent");
    let _store = seed_self(&scratch);
    let outputs: Vec<Ran> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| register(&scratch, "out/a.txt", &["--note", "same"], &[])))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    let succeeded: Vec<&Ran> = outputs.iter().filter(|ran| ran.code == 0).collect();
    assert!(!succeeded.is_empty(), "{outputs:?}");
    for ran in &outputs {
        // A request that lost the race for the store is refused as busy; none duplicates.
        assert!(ran.code == 0 || failure(ran).contains("busy"), "{ran:?}");
    }
    assert!(
        succeeded
            .iter()
            .all(|ran| ran.stdout == succeeded[0].stdout)
    );
    assert_eq!(items(&scratch).len(), 1);
}

#[test]
fn a_stdout_that_fails_after_the_commit_keeps_the_item_and_is_not_replayed() {
    let scratch = Scratch::new("stdout");
    let _store = seed_self(&scratch);
    // The reader exits at once, so the document's write fails with a broken pipe.
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg("set -o pipefail; \"$0\" \"$@\" | true; echo \"status=$?\"")
        .arg(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args([
            "register-artifact",
            "out/a.txt",
            "--kind",
            "report",
            "--note",
            "once",
        ])
        .current_dir(&scratch.base)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", scratch.root())
        .output()
        .unwrap();
    let report = String::from_utf8(output.stdout).unwrap();
    // `main` ignores a failed write and keeps the outcome's exit code; nothing is retried.
    assert!(report.contains("status=0"), "{report}");
    assert_eq!(items(&scratch).len(), 1, "the registration was committed");
    // Nothing replays it: the identical request is the stored item and adds none.
    let again = register(&scratch, "out/a.txt", &["--note", "once"], &[]);
    assert_eq!(again.code, 0, "{again:?}");
    assert_eq!(items(&scratch).len(), 1);
}
