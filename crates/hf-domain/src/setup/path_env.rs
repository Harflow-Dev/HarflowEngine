//! The `PATH` an install would give the spawned server, and the server lookup it starts from.
use super::pypath::{abspath, dirname};

/// Kept on `PATH` so the server can still reach ordinary system tools.
pub const BASE_PATH_DIRS: [&str; 6] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

/// The agent CLIs the server dispatches to, in backend order, then `git`.
pub const DEPENDENCY_BINARIES: [&str; 7] = [
    "claude",
    "codex",
    "opencode",
    "vibe",
    "agy",
    "cursor-agent",
    "git",
];

/// Server directory, the directories of the found dependencies, then the base directories, with
/// duplicates dropped keeping the first. Symlinks stay unresolved.
pub fn expected_path_env(server: &str, cwd: &str, dependencies: &[Option<String>]) -> String {
    let mut dirs = Vec::from([dirname(server)]);
    dirs.extend(
        dependencies
            .iter()
            .flatten()
            .map(|path| dirname(&abspath(cwd, path))),
    );
    dirs.extend(BASE_PATH_DIRS.iter().map(|dir| (*dir).to_owned()));
    let mut unique: Vec<String> = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique.join(":")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn orders_server_dependencies_then_base_and_dedupes() {
        let deps = vec![
            Some("/x/bin/claude".to_owned()),
            None,
            Some("/usr/bin/git".to_owned()),
        ];
        let got = expected_path_env("/x/bin/harflow-server", "/", &deps);
        assert_eq!(
            got,
            "/x/bin:/usr/bin:/opt/homebrew/bin:/usr/local/bin:/bin:/usr/sbin:/sbin"
        );
    }

    #[test]
    fn relative_dependency_is_made_absolute() {
        let got = expected_path_env(
            "/s/harflow-server",
            "/work",
            &[Some("bin/codex".to_owned())],
        );
        assert!(got.starts_with("/s:/work/bin:"));
    }
}
