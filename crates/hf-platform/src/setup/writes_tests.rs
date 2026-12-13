#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hf-writes-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_new_file_is_private_and_its_missing_directories_are_created() {
    let dir = scratch("new");
    let target = dir.join("a/b/c.json");
    write_atomic(target.to_str().unwrap(), b"{}\n").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"{}\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&target), 0o600);
    assert_eq!(names(target.parent().unwrap()), ["c.json"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_existing_file_keeps_its_mode_and_leaves_no_temporary_file() {
    let dir = scratch("mode");
    let target = dir.join("c.json");
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    write_atomic(target.to_str().unwrap(), b"new").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o640);
    assert_eq!(names(&dir), ["c.json"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_rename_removes_the_temporary_file_and_names_both_paths() {
    let dir = scratch("rename");
    let target = dir.join("c.json");
    fs::create_dir(&target).unwrap();
    let error = write_atomic(target.to_str().unwrap(), b"x").unwrap_err();
    assert!(error.starts_with("[Errno 21] Is a directory: '"), "{error}");
    assert!(error.contains("' -> '"), "{error}");
    assert_eq!(names(&dir), ["c.json"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unwritable_directory_fails_before_a_temporary_file_exists() {
    let dir = scratch("locked");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let target = dir.join("c.json");
    let result = write_atomic(target.to_str().unwrap(), b"x");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if let Err(error) = result {
        assert!(
            error.starts_with("[Errno 13] Permission denied: '"),
            "{error}"
        );
    }
    assert!(names(&dir).is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mkdir_names_the_directory_that_could_not_be_made() {
    let dir = scratch("mkdir");
    let file = dir.join("f");
    fs::write(&file, "x").unwrap();
    let below = format!("{}/sub/deep", file.display());
    let error = mkdir_p(&below).unwrap_err();
    assert_eq!(error, format!("[Errno 20] Not a directory: '{below}'"));
    assert_eq!(mkdir_p(dir.to_str().unwrap()), Ok(()));
    assert!(
        mkdir_p(file.to_str().unwrap())
            .unwrap_err()
            .starts_with("[Errno 17] File exists")
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_exclusive_copy_keeps_bytes_mode_and_times_and_never_overwrites() {
    let dir = scratch("copy");
    let source = dir.join("c.json");
    fs::write(&source, "body").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
    let backup = dir.join("c.json.bak-1");
    let (from, to) = (source.to_str().unwrap(), backup.to_str().unwrap());
    assert_eq!(copy_exclusive(from, to), CopyOutcome::Done);
    assert_eq!(fs::read(&backup).unwrap(), b"body");
    let (a, b) = (
        fs::metadata(&source).unwrap(),
        fs::metadata(&backup).unwrap(),
    );
    assert_eq!(b.mode() & 0o7777, a.mode() & 0o7777);
    assert_eq!(b.modified().unwrap(), a.modified().unwrap());
    fs::write(&backup, "taken").unwrap();
    assert_eq!(copy_exclusive(from, to), CopyOutcome::Exists);
    assert_eq!(fs::read(&backup).unwrap(), b"taken");
    let missing = dir.join("none");
    let outcome = copy_exclusive(missing.to_str().unwrap(), dir.join("x").to_str().unwrap());
    assert!(matches!(outcome, CopyOutcome::Failed(text) if text.starts_with("[Errno 2] ")));
    assert!(!dir.join("x").exists());
    fs::remove_dir_all(dir).unwrap();
}

fn retarget(link: std::path::PathBuf, to: std::path::PathBuf) -> impl Fn() {
    move || {
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&to, &link).unwrap();
    }
}

/// A root with `real/` inside, a link `p` to it, and a disposable sentinel directory outside.
fn rig(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = fs::canonicalize(scratch(&format!("{name}-root"))).unwrap();
    let outside = fs::canonicalize(scratch(&format!("{name}-outside"))).unwrap();
    fs::create_dir(root.join("real")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("p")).unwrap();
    fs::write(outside.join("sentinel"), "keep").unwrap();
    (root, outside)
}

#[test]
fn a_parent_retargeted_after_the_check_cannot_move_an_atomic_write_outside_the_root() {
    let (root, outside) = rig("retarget-write");
    let confine: OsString = root.clone().into();
    let target = format!("{}/p/c.json", root.display());
    fs::write(root.join("real/c.json"), "old").unwrap();
    fs::set_permissions(root.join("real/c.json"), fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(outside.join("c.json"), "outside").unwrap();
    fs::set_permissions(outside.join("c.json"), fs::Permissions::from_mode(0o644)).unwrap();
    let swap = retarget(root.join("p"), outside.clone());
    write_atomic_with(Some(&confine), &target, b"{}", &swap).unwrap();
    assert_eq!(fs::read(root.join("real/c.json")).unwrap(), b"{}");
    assert_eq!(
        fs::metadata(root.join("real/c.json")).unwrap().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(outside.join("c.json")).unwrap(), b"outside");
    assert_eq!(
        fs::metadata(outside.join("c.json")).unwrap().mode() & 0o777,
        0o644
    );
    assert_eq!(names(&outside), ["c.json", "sentinel"]);
    assert_eq!(names(&root.join("real")), ["c.json"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_parent_retargeted_after_the_check_cannot_move_a_backup_outside_the_root() {
    let (root, outside) = rig("retarget-copy");
    fs::write(root.join("src.json"), "body").unwrap();
    let confine: OsString = root.clone().into();
    let to = format!("{}/p/c.bak", root.display());
    let from = root.join("src.json");
    let swap = retarget(root.join("p"), outside.clone());
    let outcome = copy_exclusive_with(Some(&confine), from.to_str().unwrap(), &to, &swap);
    assert_eq!(outcome, CopyOutcome::Done);
    assert_eq!(fs::read(root.join("real/c.bak")).unwrap(), b"body");
    assert_eq!(names(&outside), ["sentinel"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_parent_that_already_resolves_outside_is_refused_before_anything_is_created() {
    let (root, outside) = rig("outside");
    std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
    let confine: OsString = root.clone().into();
    let target = format!("{}/out/c.json", root.display());
    let error = write_atomic_with(Some(&confine), &target, b"x", &|| {}).unwrap_err();
    assert!(error.contains("refuses to write"), "{error}");
    let outcome = copy_exclusive_with(Some(&confine), target.as_str(), &target, &|| {});
    assert!(matches!(outcome, CopyOutcome::Failed(text) if text.contains("refuses to write")));
    assert_eq!(names(&outside), ["sentinel"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_symlinked_parent_directory_is_written_through_to_its_target() {
    let (root, outside) = rig("through");
    let target = format!("{}/p/c.json", root.display());
    write_atomic(&target, b"{}").unwrap();
    assert_eq!(fs::read(root.join("real/c.json")).unwrap(), b"{}");
    assert!(
        fs::symlink_metadata(root.join("p"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn an_ancestor_retargeted_during_directory_creation_creates_nothing_outside_the_root() {
    let (root, outside) = rig("retarget-mkdir");
    let confine: OsString = root.clone().into();
    let target = format!("{}/p/new/sub/c.json", root.display());
    let fired = std::cell::Cell::new(false);
    let swap = retarget(root.join("p"), outside.clone());
    let once = || {
        if !fired.replace(true) {
            swap();
        }
    };
    write_atomic_with(Some(&confine), &target, b"{}", &once).unwrap();
    assert_eq!(fs::read(root.join("real/new/sub/c.json")).unwrap(), b"{}");
    assert_eq!(names(&outside), ["sentinel"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn directories_missing_under_a_parent_that_resolves_outside_are_not_created() {
    let (root, outside) = rig("mkdir-outside");
    std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
    let confine: OsString = root.clone().into();
    let target = format!("{}/out/new/c.json", root.display());
    let error = write_atomic_with(Some(&confine), &target, b"x", &|| {}).unwrap_err();
    assert!(error.contains("refuses to write"), "{error}");
    assert_eq!(names(&outside), ["sentinel"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_target_swapped_for_a_symlink_before_the_mode_read_fails_and_writes_nothing() {
    let (root, outside) = rig("swap-target");
    let target_file = root.join("real/c.json");
    fs::write(&target_file, "old").unwrap();
    let sentinel = outside.join("target");
    fs::write(&sentinel, "outside").unwrap();
    fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o644)).unwrap();
    let confine: OsString = root.clone().into();
    let path = format!("{}/real/c.json", root.display());
    let (link, to) = (target_file.clone(), sentinel.clone());
    let swap = move || {
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&to, &link).unwrap();
    };
    let error = write_atomic_with(Some(&confine), &path, b"{}", &swap).unwrap_err();
    assert!(
        error.starts_with("[Errno 62] ") || error.starts_with("[Errno 40] "),
        "{error}"
    );
    assert_eq!(fs::read(&sentinel).unwrap(), b"outside");
    assert_eq!(fs::metadata(&sentinel).unwrap().mode() & 0o777, 0o644);
    assert_eq!(names(&root.join("real")), ["c.json"]);
    assert!(
        fs::symlink_metadata(&target_file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(names(&outside), ["sentinel", "target"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_reopen_failure_keeps_its_errno_except_for_a_non_directory() {
    assert_eq!(
        reopen_error(Errno::EACCES, "/d/x"),
        "[Errno 13] Permission denied: '/d/x'"
    );
    for errno in [Errno::ENOTDIR, Errno::ELOOP] {
        assert_eq!(
            reopen_error(errno, "/d/x"),
            "[Errno 17] File exists: '/d/x'"
        );
    }
}

#[test]
fn a_directory_that_cannot_be_entered_reports_permission_denied_not_exists() {
    let dir = scratch("denied");
    let locked = dir.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let below = format!("{}/sub", locked.display());
    let result = mkdir_p(&below);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    // A superuser can enter a mode-000 directory, so the denial cannot be provoked there.
    if !nix::unistd::geteuid().is_root() {
        assert_eq!(
            result,
            Err(format!("[Errno 13] Permission denied: '{below}'")),
            "creating below a mode-000 directory must fail with permission denied"
        );
    }
    assert!(names(&locked).is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_backup_of_a_private_or_read_only_source_ends_with_the_sources_mode() {
    for bits in [0o600, 0o400, 0o644] {
        let dir = scratch(&format!("backup-mode-{bits:o}"));
        let source = dir.join("c.json");
        fs::write(&source, "secret").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(bits)).unwrap();
        let backup = dir.join("c.json.bak-1");
        let outcome = copy_exclusive(source.to_str().unwrap(), backup.to_str().unwrap());
        assert_eq!(outcome, CopyOutcome::Done);
        assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o7777, bits);
        fs::remove_dir_all(dir).unwrap();
    }
}
