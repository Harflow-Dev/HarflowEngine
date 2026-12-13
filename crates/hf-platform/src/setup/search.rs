//! `shutil.which`: the first `PATH` entry holding an executable file, in Python 3.11's terms.
use nix::unistd::{AccessFlags, access};
use std::{fs, path::Path};

/// What Python's `os.confstr("CS_PATH")` gives when `PATH` is unset.
#[cfg(target_os = "macos")]
const DEFAULT_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[cfg(not(target_os = "macos"))]
const DEFAULT_PATH: &str = "/bin:/usr/bin";

fn is_executable_file(candidate: &Path) -> bool {
    fs::metadata(candidate).is_ok_and(|meta| !meta.is_dir())
        && access(candidate, AccessFlags::X_OK).is_ok()
}

/// The first of `entries` holding an executable `name`; repeated entries count once. An empty
/// entry is the working directory, so its candidate stays relative to it. `cwd` says where that
/// is when the process's own is not wanted (tests); `None` uses the process's.
pub fn which_entries(name: &str, entries: &[String], cwd: Option<&Path>) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for dir in entries.iter().map(String::as_str) {
        if seen.contains(&dir) {
            continue;
        }
        seen.push(dir);
        let candidate = match dir {
            "" => name.to_owned(),
            dir if dir.ends_with('/') => format!("{dir}{name}"),
            dir => format!("{dir}/{name}"),
        };
        let probe = match cwd {
            Some(base) if !candidate.starts_with('/') => base.join(&candidate),
            _ => Path::new(&candidate).to_path_buf(),
        };
        if is_executable_file(&probe) {
            return Some(candidate);
        }
    }
    None
}

/// `path` is the value of `PATH`, `None` when unset. An empty `PATH` finds nothing.
pub fn which(name: &str, path: Option<&str>) -> Option<String> {
    let path = path.unwrap_or(DEFAULT_PATH);
    if path.is_empty() {
        return None;
    }
    let entries: Vec<String> = path.split(':').map(str::to_owned).collect();
    which_entries(name, &entries, None)
}

/// `which` over this process's `PATH`. Entries that are not UTF-8 cannot be shown or compared as
/// text, so they are dropped one by one; an empty entry that remains still means the working
/// directory, and a `PATH` that was empty to begin with finds nothing.
pub fn which_env(name: &str) -> Option<String> {
    let Some(value) = std::env::var_os("PATH") else {
        return which(name, None);
    };
    if value.is_empty() {
        return None;
    }
    let entries: Vec<String> = std::env::split_paths(&value)
        .filter_map(|entry| entry.into_os_string().into_string().ok())
        .collect();
    which_entries(name, &entries, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hf-setup-which-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        dir
    }

    fn make(path: &Path, mode: u32) {
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn finds_executables_only_and_skips_directories() {
        let dir = scratch("kinds");
        let bin = dir.join("bin");
        make(&bin.join("tool"), 0o755);
        make(&bin.join("plain"), 0o644);
        fs::create_dir_all(bin.join("subdir")).unwrap();
        let path = format!("{}:{}", bin.display(), bin.display());
        assert_eq!(
            which("tool", Some(&path)),
            Some(format!("{}/tool", bin.display()))
        );
        assert_eq!(which("plain", Some(&path)), None);
        assert_eq!(which("subdir", Some(&path)), None);
        assert_eq!(which("tool", Some("")), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_entry_means_the_working_directory_and_stays_relative() {
        let dir = scratch("cwd");
        make(&dir.join("cwd-tool"), 0o755);
        let entries = vec![String::new(), "/nonexistent".to_owned()];
        assert_eq!(
            which_entries("cwd-tool", &entries, Some(&dir)),
            Some("cwd-tool".to_owned())
        );
        assert_eq!(which_entries("absent", &entries, Some(&dir)), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_entry_left_after_filtering_still_means_the_working_directory() {
        let dir = scratch("kept-empty");
        make(&dir.join("t"), 0o755);
        let kept = vec![String::new()];
        assert_eq!(which_entries("t", &kept, Some(&dir)), Some("t".to_owned()));
        assert_eq!(which_entries("t", &[], Some(&dir)), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trailing_slash_entries_are_not_doubled() {
        let dir = scratch("slash");
        make(&dir.join("bin/tool"), 0o755);
        let path = format!("{}/bin/", dir.display());
        assert_eq!(
            which("tool", Some(&path)),
            Some(format!("{}/bin/tool", dir.display()))
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
