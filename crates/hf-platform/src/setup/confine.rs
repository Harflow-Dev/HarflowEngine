//! The test-only confinement of every write `harflow-setup` makes. When
//! `HARFLOW_SETUP_TEST_CONFINE_ROOT` is set, a write is refused unless its destination, resolved
//! through symlinks, lies beneath the canonical root. The variable only restricts; production
//! never sets it, and an unusable root refuses everything.
use super::realpath::realpath;
use std::{ffi::OsString, path::Path};

pub const ENV: &str = "HARFLOW_SETUP_TEST_CONFINE_ROOT";

/// Refuses `path` when the variable is set and the destination escapes the root. A destination
/// that does not exist yet is resolved through its deepest existing ancestor, so missing nested
/// directories beneath the root stay allowed and a dangling link is followed to its target.
pub fn check(path: &str) -> Result<(), String> {
    check_against(std::env::var_os(ENV), path)
}

pub fn check_against(root: Option<OsString>, path: &str) -> Result<(), String> {
    let Some(root) = root else {
        return Ok(());
    };
    let shown = root.to_string_lossy().into_owned();
    let canonical = std::fs::canonicalize(&root).map_err(|error| {
        format!("{ENV} {shown:?} is not usable: {error}; refusing to write {path}")
    })?;
    let resolved = realpath(path)
        .map_err(|error| format!("{ENV} cannot resolve {path}: {error}; refusing to write it"))?;
    if Path::new(&resolved).starts_with(&canonical) {
        Ok(())
    } else {
        Err(format!(
            "{ENV} refuses to write {path}: it resolves to {resolved}, outside {}",
            canonical.display()
        ))
    }
}

/// Refuses a destination whose already-opened parent directory, at its canonical path, lies
/// outside the root. The path comes from the directory handle, so a symlink swapped after the
/// handle was opened cannot change what was checked.
pub fn check_directory(
    root: Option<&OsString>,
    canonical_dir: &Path,
    destination: &str,
) -> Result<(), String> {
    let Some(root) = root else {
        return Ok(());
    };
    let shown = root.to_string_lossy().into_owned();
    let canonical = std::fs::canonicalize(root).map_err(|error| {
        format!("{ENV} {shown:?} is not usable: {error}; refusing to write {destination}")
    })?;
    if canonical_dir.starts_with(&canonical) {
        Ok(())
    } else {
        Err(format!(
            "{ENV} refuses to write {destination}: its directory resolves to {}, outside {}",
            canonical_dir.display(),
            canonical.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hf-confine-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn no_variable_allows_everything() {
        assert_eq!(check_against(None, "/anywhere/at/all"), Ok(()));
    }

    #[test]
    fn missing_nested_directories_beneath_the_root_are_allowed() {
        let root = scratch("nested");
        let target = root.join("a/b/c.json");
        let ok = check_against(Some(root.clone().into()), target.to_str().unwrap());
        assert_eq!(ok, Ok(()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_path_outside_and_a_symlink_out_are_refused() {
        let root = scratch("escape-root");
        let outside = scratch("escape-outside");
        symlink(&outside, root.join("link")).unwrap();
        symlink(outside.join("later.json"), root.join("dangling")).unwrap();
        let confined = |path: &std::path::Path| {
            check_against(Some(root.clone().into()), path.to_str().unwrap())
        };
        assert!(confined(&outside.join("x")).is_err());
        assert!(confined(&root.join("link/x.json")).is_err());
        assert!(confined(&root.join("dangling")).is_err());
        assert!(confined(&root.join("../elsewhere")).is_err());
        assert!(check_against(Some("/no/such/root/dir".into()), "/tmp/x").is_err());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
