#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Safety under concurrent replacement: while the target file or one of its ancestor
//! directories is swapped for a symlink, a directory, a FIFO or an outside file, an
//! observation either fails or describes the in-repository regular file. `observe` has no
//! seam between its walk and its `fstat`, so these runs are probabilistic stress tests of
//! the no-follow descriptor walk, not deterministic interleavings.
use hf_platform::ctl::artifact_register::RegisterTargets;
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const ROUNDS: usize = 400;

/// Stops the swapper however the observer ends, so a failed assertion cannot hang the scope.
struct Stop<'a>(&'a AtomicBool);
impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let base = std::env::temp_dir().join(format!("hf-artifact-race-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("repo/out")).unwrap();
    fs::create_dir_all(base.join("outside")).unwrap();
    fs::write(base.join("outside/a.txt"), b"seven..").unwrap();
    fs::write(base.join("repo/out/a.txt"), b"fourteen bytes").unwrap();
    Scratch(fs::canonicalize(&base).unwrap())
}

/// Runs `swap` in a loop beside `ROUNDS` observations of `out/a.txt` and checks every result.
fn race(s: &Scratch, accepted_sizes: &[u64], swap: impl Fn(&Path) + Sync) {
    let stop = AtomicBool::new(false);
    let repo = s.0.join("repo");
    let (mut ok, mut failed) = (0, 0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                swap(&s.0);
            }
        });
        let _stop = Stop(&stop);
        for _ in 0..ROUNDS {
            match RegisterTargets::new().observe(repo.to_str().unwrap(), "out/a.txt") {
                Ok(found) => {
                    ok += 1;
                    // A renamed directory is still inside the repository.
                    assert!(
                        found.path.starts_with(repo.to_str().unwrap()),
                        "{}",
                        found.path
                    );
                    assert!(found.path.ends_with("/a.txt"), "{}", found.path);
                    assert!(
                        accepted_sizes.contains(&found.observation.size),
                        "{:?}",
                        found.observation
                    );
                }
                Err(_) => failed += 1,
            }
        }
    });
    assert_eq!(ok + failed, ROUNDS);
}

#[test]
fn a_target_swapped_for_other_kinds_never_registers_anything_but_a_repository_file() {
    let s = scratch("file");
    let counter = std::sync::atomic::AtomicU32::new(0);
    race(&s, &[14, 20], |base| {
        let round = counter.fetch_add(1, Ordering::SeqCst);
        let target = base.join("repo/out/a.txt");
        let staged = base.join("repo/out/.staged");
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_dir(&staged);
        match round % 4 {
            0 => fs::write(&staged, b"twenty bytes of text").unwrap(),
            1 => symlink(base.join("outside/a.txt"), &staged).unwrap(),
            2 => {
                let _ = Command::new("/usr/bin/mkfifo").arg(&staged).status();
            }
            _ => fs::create_dir(&staged).unwrap(),
        }
        if round % 4 == 3 {
            // A directory cannot replace a file in place.
            let _ = fs::remove_file(&target);
        }
        let _ = fs::rename(&staged, &target);
        std::thread::sleep(Duration::from_micros(200));
        // Restore the plain file for the next round.
        if fs::symlink_metadata(&target).is_ok_and(|m| !m.is_file()) {
            let _ = fs::remove_file(&target);
            let _ = fs::remove_dir(&target);
            let _ = fs::remove_file(&staged);
            let _ = fs::write(&staged, b"fourteen bytes");
            let _ = fs::rename(&staged, &target);
        }
    });
}

#[test]
fn an_ancestor_directory_swapped_for_a_symlink_never_registers_an_outside_file() {
    let s = scratch("ancestor");
    race(&s, &[14], |base| {
        let repo = base.join("repo");
        if fs::rename(repo.join("out"), repo.join("out-real")).is_err() {
            return;
        }
        let _ = symlink(base.join("outside"), repo.join("out"));
        std::thread::sleep(Duration::from_micros(300));
        let _ = fs::remove_file(repo.join("out"));
        let _ = fs::rename(repo.join("out-real"), repo.join("out"));
    });
}
