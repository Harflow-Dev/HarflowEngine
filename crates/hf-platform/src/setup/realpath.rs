//! `os.path.realpath` of CPython 3.11, non-strict: resolves symlinks component by component,
//! keeps what does not exist, and leaves a symlink loop unresolved rather than failing.
use super::errors::os_error_text;
use hf_domain::{ctl::text::py_repr, setup::pypath::abspath};
use std::{collections::HashMap, fs};

fn join(base: &str, name: &str) -> String {
    if name.starts_with('/') {
        name.to_owned()
    } else if base.is_empty() || base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// `posixpath.split`.
fn split(path: &str) -> (String, String) {
    let cut = path.rfind('/').map_or(0, |at| at + 1);
    let head = &path[..cut];
    let head = if head.is_empty() || head.chars().all(|c| c == '/') {
        head
    } else {
        head.trim_end_matches('/')
    };
    (head.to_owned(), path[cut..].to_owned())
}

type Seen = HashMap<String, Option<String>>;

fn step_up(path: &str) -> String {
    if path.is_empty() {
        return "..".to_owned();
    }
    let (head, last) = split(path);
    if last == ".." {
        join(&join(&head, ".."), "..")
    } else {
        head
    }
}

/// Reads a link's target as text. A non-UTF-8 target is refused (never made lossy); any other
/// failure keeps Python's `os.readlink` text, which `realpath` does not catch.
pub type ReadLink<'a> = &'a dyn Fn(&str) -> std::io::Result<std::path::PathBuf>;

fn target_of(read_link: ReadLink, link: &str) -> Result<String, String> {
    let target = read_link(link).map_err(|error| os_error_text(&error, link))?;
    target.into_os_string().into_string().map_err(|_| {
        [
            "the symlink target of ",
            &py_repr(link),
            " is not valid UTF-8",
        ]
        .concat()
    })
}

fn joinrealpath(
    start: String,
    rest: &str,
    seen: &mut Seen,
    read_link: ReadLink,
) -> Result<(String, bool), String> {
    let (mut path, mut rest) = match rest.strip_prefix('/') {
        Some(stripped) => ("/".to_owned(), stripped.to_owned()),
        None => (start, rest.to_owned()),
    };
    while !rest.is_empty() {
        let (name, tail) = rest
            .split_once('/')
            .map_or((rest.clone(), String::new()), |(n, t)| {
                (n.to_owned(), t.to_owned())
            });
        rest = tail;
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            path = step_up(&path);
            continue;
        }
        let newpath = join(&path, &name);
        if !fs::symlink_metadata(&newpath).is_ok_and(|meta| meta.file_type().is_symlink()) {
            path = newpath;
            continue;
        }
        match seen.get(&newpath).cloned() {
            Some(Some(resolved)) => {
                path = resolved;
                continue;
            }
            Some(None) => return Ok((join(&newpath, &rest), false)),
            None => {}
        }
        seen.insert(newpath.clone(), None);
        let target = target_of(read_link, &newpath)?;
        let (resolved, resolved_all) = joinrealpath(path.clone(), &target, seen, read_link)?;
        if !resolved_all {
            return Ok((join(&resolved, &rest), false));
        }
        path = resolved;
        seen.insert(newpath, Some(path.clone()));
    }
    Ok((path, true))
}

/// The working directory as text, or the text of why it cannot be had.
pub fn current_dir_text() -> Result<String, String> {
    std::env::current_dir()
        .map_err(|_| "[Errno 2] No such file or directory".to_owned())?
        .into_os_string()
        .into_string()
        .map_err(|_| "the working directory is not valid UTF-8".to_owned())
}

/// `os.path.realpath` with the link reader and the working directory supplied (tests replace
/// them). The working directory is asked for only when the result is relative, as `abspath` does.
pub fn realpath_in(
    path: &str,
    read_link: ReadLink,
    cwd: &dyn Fn() -> Result<String, String>,
) -> Result<String, String> {
    let (resolved, _) = joinrealpath(String::new(), path, &mut Seen::new(), read_link)?;
    if resolved.starts_with('/') {
        return Ok(abspath("/", &resolved));
    }
    Ok(abspath(&cwd()?, &resolved))
}

pub fn realpath_with(path: &str, read_link: ReadLink) -> Result<String, String> {
    realpath_in(path, read_link, &current_dir_text)
}

pub fn realpath(path: &str) -> Result<String, String> {
    realpath_with(path, &|link| fs::read_link(link))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hf-setup-realpath-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("real/sub")).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn resolves_chains_relative_targets_and_dangling_links() {
        let dir = scratch("chains");
        let d = |name: &str| dir.join(name).to_string_lossy().into_owned();
        symlink("real/sub", d("a")).unwrap();
        symlink("a", d("b")).unwrap();
        symlink("missing/file", d("dangling")).unwrap();
        symlink("..", d("real/sub/up")).unwrap();
        assert_eq!(realpath(&d("b")).unwrap(), d("real/sub"));
        assert_eq!(realpath(&d("dangling")).unwrap(), d("missing/file"));
        assert_eq!(realpath(&d("real/sub/up/./sub")).unwrap(), d("real/sub"));
        assert_eq!(realpath(&d("real/nothing/../sub")).unwrap(), d("real/sub"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_loop_stays_in_place_instead_of_failing() {
        let dir = scratch("loop");
        let d = |name: &str| dir.join(name).to_string_lossy().into_owned();
        symlink("two", d("one")).unwrap();
        symlink("one", d("two")).unwrap();
        let resolved = realpath(&format!("{}/rest", d("one"))).unwrap();
        assert!(
            resolved.starts_with(&dir.to_string_lossy().into_owned()),
            "{resolved}"
        );
        assert!(resolved.ends_with("/rest"), "{resolved}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_non_utf8_target_is_refused_not_made_lossy() {
        use std::os::unix::ffi::OsStrExt;
        let dir = scratch("bytes");
        let link = dir.join("l").to_string_lossy().into_owned();
        symlink(std::ffi::OsStr::from_bytes(b"/x\xff"), &link).unwrap();
        let error = realpath(&link).unwrap_err();
        assert!(
            error.starts_with("the symlink target of '") && error.ends_with("' is not valid UTF-8"),
            "{error}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failing_readlink_propagates_with_pythons_text() {
        let dir = scratch("readlink");
        let link = dir.join("l").to_string_lossy().into_owned();
        symlink("real", &link).unwrap();
        let denied = |_: &str| Err(std::io::Error::from_raw_os_error(13));
        let error = realpath_with(&link, &denied).unwrap_err();
        assert_eq!(error, format!("[Errno 13] Permission denied: '{link}'"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_absolute_path_resolves_without_a_working_directory() {
        let dir = scratch("nocwd");
        let link = dir.join("l").to_string_lossy().into_owned();
        symlink(dir.join("real").to_str().unwrap(), &link).unwrap();
        let gone = || Err("[Errno 2] No such file or directory".to_owned());
        let resolved = realpath_in(&link, &|p| fs::read_link(p), &gone).unwrap();
        assert_eq!(resolved, dir.join("real").to_string_lossy());
        assert_eq!(
            realpath_in("rel", &|p| fs::read_link(p), &gone).unwrap_err(),
            "[Errno 2] No such file or directory"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
