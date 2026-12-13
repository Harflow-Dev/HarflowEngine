//! The path arithmetic of Python's `posixpath` and `pathlib` that setup output depends on.
//! Text is `&str`: setup refuses paths that are not UTF-8 rather than rendering them lossily.

fn or_dot(text: String) -> String {
    if text.is_empty() {
        ".".to_owned()
    } else {
        text
    }
}

/// `posixpath.normpath`: collapses `.`, `..` and repeated slashes, keeping exactly two leading slashes.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let initial = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else {
        usize::from(path.starts_with('/'))
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part != ".." || (initial == 0 && parts.is_empty()) || parts.last() == Some(&"..") {
            parts.push(part);
        } else {
            parts.pop();
        }
    }
    or_dot(["/".repeat(initial), parts.join("/")].concat())
}

/// `os.path.abspath` against `cwd`.
pub fn abspath(cwd: &str, path: &str) -> String {
    if path.starts_with('/') {
        normpath(path)
    } else {
        normpath(&[cwd, "/", path].concat())
    }
}

/// `os.path.dirname`: everything before the last slash, without trailing slashes unless all slashes.
pub fn dirname(path: &str) -> String {
    let cut = path.rfind('/').map_or(0, |at| at + 1);
    let head = &path[..cut];
    if head.chars().all(|c| c == '/') {
        head.to_owned()
    } else {
        head.trim_end_matches('/').to_owned()
    }
}

/// `str(pathlib.PurePosixPath(text))`: drops empty and `.` parts, keeps `..`, keeps exactly two
/// leading slashes and collapses three or more to one.
pub fn pathlib(text: &str) -> String {
    let root = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = text
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    or_dot([root, &parts.join("/")].concat())
}

/// `Path(base) / name`, where `name` is already relative.
pub fn pathlib_join(base: &str, name: &str) -> String {
    pathlib(&[base, "/", name].concat())
}

/// `os.path.expanduser`, for `~` and `~/...` only; `~user` needs the account database and is kept.
pub fn expanduser(path: &str, home: Option<&str>) -> String {
    let split = path.find('/').unwrap_or(path.len());
    let Some(home) = home.filter(|_| path.starts_with('~') && split == 1) else {
        return path.to_owned();
    };
    let joined = [home.trim_end_matches('/'), &path[split..]].concat();
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// `Path.home()` from the value of `HOME`.
pub fn home_dir(home: Option<&str>) -> Option<String> {
    home.map(|raw| pathlib(&expanduser("~", Some(raw))))
}

/// The path a client CLI started in the home directory resolves: `~` expanded, relative to `home`.
pub fn cli_relative(path: &str, home: &str) -> String {
    let expanded = pathlib(&expanduser(path, Some(home)));
    if expanded.starts_with('/') {
        expanded
    } else {
        pathlib_join(home, &expanded)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn normpath_matches_posixpath() {
        for (input, want) in [
            ("", "."),
            ("/", "/"),
            ("//", "//"),
            ("///", "/"),
            ("a//b/./c/..", "a/b"),
            ("../a", "../a"),
            ("/../a", "/a"),
            ("//x", "//x"),
            ("///x", "/x"),
            ("a/../..", ".."),
        ] {
            assert_eq!(normpath(input), want, "{input}");
        }
    }

    #[test]
    fn dirname_matches_posixpath() {
        for (input, want) in [
            ("/a/b", "/a"),
            ("/a", "/"),
            ("a", ""),
            ("/a//b", "/a"),
            ("//", "//"),
            ("a/b/", "a/b"),
        ] {
            assert_eq!(dirname(input), want, "{input}");
        }
    }

    #[test]
    fn pathlib_keeps_two_leading_slashes_and_dotdot() {
        for (input, want) in [
            ("", "."),
            ("//x", "//x"),
            ("///x", "/x"),
            ("a/./b//c/", "a/b/c"),
            ("../x/..", "../x/.."),
            ("/", "/"),
        ] {
            assert_eq!(pathlib(input), want, "{input}");
        }
    }

    #[test]
    fn home_and_cli_relative() {
        assert_eq!(home_dir(Some("/h//m/")).as_deref(), Some("/h/m"));
        assert_eq!(home_dir(Some("")).as_deref(), Some("/"));
        assert_eq!(home_dir(None), None);
        assert_eq!(cli_relative("rel/dir", "/h"), "/h/rel/dir");
        assert_eq!(cli_relative("~/x", "/h"), "/h/x");
        assert_eq!(cli_relative("/abs/", "/h"), "/abs");
    }
}
