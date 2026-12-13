#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `RegisterTargets::observe` against real files: relative joins, the canonical spelling,
//! the file kinds, the protected names along the lexical and the canonical spelling, and
//! the observation taken from the walked descriptor. The environment namespaces cannot be
//! varied here (the workspace forbids the unsafe call that sets a variable).
use hf_domain::ctl::history::Observation;
use hf_platform::ctl::artifact_register::{RegisterTargets, artifact_id};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

const NOT_REGULAR: &str = "Artifact must be an existing regular file";
const OUTSIDE: &str = "Artifact path has no valid covering task authority";
const STATE: &str = "Artifact is in protected bridge or backend state";
const CONFIGURATION: &str = "Artifact is in protected backend configuration";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = restore(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn restore(path: &Path) -> std::io::Result<()> {
    if path.is_dir() && !path.is_symlink() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(path)? {
            restore(&entry?.path())?;
        }
    }
    Ok(())
}

fn scratch(name: &str) -> Scratch {
    let base = std::env::temp_dir().join(format!(
        "hf-artifact-register-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("repo/out")).unwrap();
    Scratch(fs::canonicalize(&base).unwrap())
}

impl Scratch {
    fn repo(&self) -> String {
        self.0.join("repo").to_str().unwrap().into()
    }
    fn file(&self, relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"artifact bytes").unwrap();
        path
    }
    fn observe(
        &self,
        spelling: &str,
    ) -> Result<hf_application::ctl::artifact_register::Target, String> {
        RegisterTargets::new().observe(&self.repo(), spelling)
    }
    fn refused(&self, spelling: &str) -> String {
        self.observe(spelling).unwrap_err()
    }
}

fn observed(path: &Path) -> Observation {
    let info = fs::metadata(path).unwrap();
    Observation {
        device: info.dev(),
        inode: info.ino(),
        size: info.size(),
        mtime_ns: info.mtime() * 1_000_000_000 + info.mtime_nsec(),
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn a_regular_file_is_observed_from_its_own_metadata() {
    let s = scratch("plain");
    let path = s.file("repo/out/a.txt");
    let found = s.observe(text(&path)).unwrap();
    assert_eq!(found.path, text(&path));
    assert_eq!(found.observation, observed(&path));
    assert_eq!(found.observation.size, 14);
}

#[test]
fn a_relative_spelling_joins_the_recorded_repository() {
    let s = scratch("relative");
    let path = s.file("repo/out/a.txt");
    for spelling in ["out/a.txt", "./out//a.txt", "out/../out/a.txt"] {
        assert_eq!(s.observe(spelling).unwrap().path, text(&path), "{spelling}");
    }
    // A repository recorded through a symlink still judges against its canonical spelling.
    symlink(s.0.join("repo"), s.0.join("repolink")).unwrap();
    let through = RegisterTargets::new()
        .observe(text(&s.0.join("repolink")), "out/a.txt")
        .unwrap();
    assert_eq!(through.path, text(&path));
    let missing = RegisterTargets::new().observe(text(&s.0.join("absent")), "out/a.txt");
    assert_eq!(
        missing.unwrap_err(),
        "Recorded repository authority is unavailable"
    );
}

#[test]
fn the_stored_path_is_canonical_and_a_symlink_inside_the_repository_is_followed() {
    let s = scratch("canonical");
    let path = s.file("repo/out/a.txt");
    symlink(&path, s.0.join("repo/link.txt")).unwrap();
    symlink("out", s.0.join("repo/dir")).unwrap();
    for spelling in ["link.txt", "dir/a.txt"] {
        let found = s.observe(spelling).unwrap();
        assert_eq!(found.path, text(&path), "{spelling}");
        assert_eq!(found.observation, observed(&path));
    }
}

#[test]
fn escapes_and_outside_paths_have_no_covering_authority() {
    let s = scratch("outside");
    let outside = s.file("outside.txt");
    s.file("elsewhere/b.txt");
    symlink(&outside, s.0.join("repo/escape.txt")).unwrap();
    symlink("../elsewhere", s.0.join("repo/escape-dir")).unwrap();
    for spelling in [
        text(&outside),
        "../outside.txt",
        "escape.txt",
        "escape-dir/b.txt",
        text(&s.0.join("elsewhere/b.txt")),
    ] {
        assert_eq!(s.refused(spelling), OUTSIDE, "{spelling}");
    }
}

#[test]
fn directories_fifos_and_missing_files_are_not_registrable() {
    let s = scratch("kinds");
    assert_eq!(s.refused("out"), NOT_REGULAR);
    let fifo = s.0.join("repo/out/p");
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        s.refused("out/p"),
        NOT_REGULAR,
        "a FIFO is not opened for reading"
    );
    let joined = s.0.join("repo/out/none.txt");
    assert_eq!(
        s.refused("out/none.txt"),
        format!("[Errno 2] No such file or directory: '{}'", text(&joined))
    );
}

#[test]
fn an_unreadable_file_and_an_unsearchable_directory_are_inaccessible() {
    let s = scratch("access");
    let path = s.file("repo/out/a.txt");
    let probe = s.0.join("probe");
    fs::create_dir_all(&probe).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o000)).unwrap();
    let privileged = fs::read_dir(&probe).is_ok();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    if privileged {
        return;
    }
    // Without owner read permission the event-only open fails with EACCES, so the file is
    // refused either by the kernel's errno text or by the access check.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let refused = s.refused("out/a.txt");
    assert!(
        refused == "Artifact file is inaccessible"
            || refused.starts_with("[Errno 13] Permission denied: '"),
        "{refused}"
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(s.0.join("repo/out"), fs::Permissions::from_mode(0o000)).unwrap();
    let denied = s.refused("out/a.txt");
    assert!(
        denied.starts_with("[Errno 13] Permission denied: '"),
        "{denied}"
    );
}

#[test]
fn protected_names_are_refused_along_the_requested_spelling() {
    let s = scratch("names");
    for name in [
        ".git",
        ".config",
        ".claude",
        ".codex",
        ".vibe",
        ".harflow",
        ".polybridge",
    ] {
        s.file(&format!("repo/{name}/f.txt"));
        assert_eq!(s.refused(&format!("{name}/f.txt")), STATE, "{name}");
    }
    // The name is judged where it appears, not only at the end.
    s.file("repo/.git/deep/er/f.txt");
    assert_eq!(s.refused(".git/deep/er/f.txt"), STATE);
}

#[test]
fn the_backend_configuration_namespaces_are_refused() {
    let s = scratch("namespaces");
    for relative in [
        ".cursor/rules.txt",
        ".mcp.json",
        ".gemini/settings.txt",
        ".antigravity/x",
        ".agents/skills/s.txt",
        "opencode.json",
        "opencode.jsonc",
        ".opencode/o.txt",
    ] {
        s.file(&format!("repo/{relative}"));
        assert_eq!(s.refused(relative), CONFIGURATION, "{relative}");
    }
}

#[test]
fn a_protected_name_is_found_on_the_lexical_or_the_canonical_spelling() {
    let s = scratch("both");
    s.file("repo/.git/f.txt");
    s.file("repo/out/a.txt");
    // Lexical only: the walk passes through `.git`, the canonical file does not.
    assert_eq!(s.refused(".git/../out/a.txt"), STATE);
    symlink("out", s.0.join("repo/.cache")).unwrap();
    fs::rename(s.0.join("repo/.git"), s.0.join("repo/.git-real")).unwrap();
    symlink("out", s.0.join("repo/.git")).unwrap();
    assert_eq!(
        s.refused(".git/a.txt"),
        STATE,
        "a protected symlink name over a plain target"
    );
    fs::remove_file(s.0.join("repo/.git")).unwrap();
    // Canonical only: an innocent name that resolves into protected state.
    fs::rename(s.0.join("repo/.git-real"), s.0.join("repo/.git")).unwrap();
    symlink(".git", s.0.join("repo/alias")).unwrap();
    symlink(".git/f.txt", s.0.join("repo/innocent.txt")).unwrap();
    assert_eq!(s.refused("alias/f.txt"), STATE);
    assert_eq!(s.refused("innocent.txt"), STATE);
}

#[test]
fn a_negative_mtime_is_observed_as_a_negative_value() {
    let s = scratch("epoch");
    let path = s.file("repo/out/old.txt");
    let status = Command::new("/usr/bin/touch")
        .args(["-t", "196901010000"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let found = s.observe("out/old.txt").unwrap();
    assert!(found.observation.mtime_ns < 0, "{:?}", found.observation);
    assert_eq!(found.observation, observed(&path));
}

#[test]
fn an_overlong_spelling_is_refused_before_the_file_system_is_touched() {
    let s = scratch("long");
    let spelling = "a".repeat(4097);
    assert_eq!(
        s.refused(&spelling),
        "path must be a string of at most 4096 UTF-8 bytes"
    );
    assert!(s.observe(&"a/".repeat(2048)).is_err());
}

#[test]
fn an_artifact_id_is_a_fresh_version_4_uuid() {
    let first = artifact_id().unwrap();
    let second = artifact_id().unwrap();
    assert_ne!(first, second);
    for id in [&first, &second] {
        let bytes = id.as_bytes();
        assert_eq!(bytes.len(), 36, "{id}");
        assert!([8, 13, 18, 23].iter().all(|at| bytes[*at] == b'-'), "{id}");
        assert_eq!(bytes[14], b'4', "{id}");
        assert!(matches!(bytes[19], b'8' | b'9' | b'a' | b'b'), "{id}");
        assert!(
            id.bytes()
                .all(|b| b == b'-' || b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
    }
}
