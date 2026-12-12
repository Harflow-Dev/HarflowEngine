//! Absolute path resolution with Python's non-strict `Path.resolve()` semantics: the
//! longest existing prefix is resolved through symbolic links and the missing remainder
//! is appended with lexical `.` and `..` handling, as `os.path.realpath` does.
use hf_application::workflow::ports::PathResolver;
use std::collections::HashMap;
use std::path::Path;

#[cfg(target_os = "macos")]
const ELOOP: i32 = 62;
#[cfg(not(target_os = "macos"))]
const ELOOP: i32 = 40;

#[derive(Clone, Copy, Debug, Default)]
pub struct FsPathResolver;

enum Step {
    Name(String),
    /// The symbolic link at this path has been resolved to the current path.
    Resolved(String),
}

fn join(path: &str, name: &str) -> String {
    if path.ends_with('/') {
        format!("{path}{name}")
    } else {
        format!("{path}/{name}")
    }
}

fn parent(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/".to_string(),
        Some((head, _)) => head.to_string(),
    }
}

fn push_components(todo: &mut Vec<Step>, text: &str) {
    for name in text.rsplit('/') {
        todo.push(Step::Name(name.to_string()));
    }
}

/// `posixpath.normpath` of an absolute path.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

fn realpath(absolute: &str) -> Result<String, String> {
    let mut path = String::from("/");
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    let mut todo = Vec::new();
    push_components(&mut todo, absolute.trim_start_matches('/'));
    while let Some(step) = todo.pop() {
        let name = match step {
            Step::Resolved(link) => {
                seen.insert(link, Some(path.clone()));
                continue;
            }
            Step::Name(name) => name,
        };
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            path = parent(&path);
            continue;
        }
        let candidate = join(&path, &name);
        let is_link = std::fs::symlink_metadata(&candidate)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link {
            path = candidate;
            continue;
        }
        match seen.get(&candidate) {
            Some(Some(cached)) => {
                path.clone_from(cached);
                continue;
            }
            Some(None) => {
                // A loop: the resolved part and the rest, unchanged.
                let mut rest = candidate;
                while let Some(item) = todo.pop() {
                    if let Step::Name(name) = item {
                        rest = join(&rest, &name);
                    }
                }
                return Ok(normalize(&rest));
            }
            None => {}
        }
        seen.insert(candidate.clone(), None);
        let target = std::fs::read_link(&candidate).map_err(|error| error.to_string())?;
        let target = target
            .to_str()
            .ok_or_else(|| "symbolic link target is not valid UTF-8".to_string())?;
        todo.push(Step::Resolved(candidate));
        if target.starts_with('/') {
            path = String::from("/");
        }
        push_components(&mut todo, target.trim_start_matches('/'));
    }
    Ok(normalize(&path))
}

impl PathResolver for FsPathResolver {
    fn resolve_absolute(&self, path: &str) -> Result<String, String> {
        if path.contains('\0') {
            return Err("embedded null byte".to_string());
        }
        if !path.starts_with('/') {
            return Err(format!("path is not absolute: {path}"));
        }
        let resolved = realpath(path)?;
        // Non-strict resolution does not fail on a symbolic link loop; a stat does.
        if let Err(error) = std::fs::metadata(Path::new(&resolved))
            && error.raw_os_error() == Some(ELOOP)
        {
            return Err(format!("Symlink loop from {}", py_quote(&resolved)));
        }
        Ok(resolved)
    }
}

fn py_quote(text: &str) -> String {
    hf_domain::ctl::text::py_repr(text)
}

#[cfg(test)]
mod tests {
    use super::FsPathResolver;
    use hf_application::workflow::ports::PathResolver;

    fn resolve(path: &str) -> Result<String, String> {
        FsPathResolver.resolve_absolute(path)
    }

    #[test]
    fn a_missing_path_is_resolved_lexically() {
        assert_eq!(
            resolve("/nonexistent-r10b/a/").unwrap(),
            "/nonexistent-r10b/a"
        );
        assert_eq!(
            resolve("/nonexistent-r10b/x/../y//z/").unwrap(),
            "/nonexistent-r10b/y/z"
        );
        assert_eq!(resolve("/..").unwrap(), "/");
        assert_eq!(resolve("/a\0b"), Err("embedded null byte".to_string()));
    }

    #[test]
    fn symbolic_links_resolve_before_dot_dot() {
        let root = std::env::temp_dir().join(format!("hf-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("real/inner")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        std::os::unix::fs::symlink(root.join("real/inner"), root.join("link")).unwrap();
        std::os::unix::fs::symlink("link", root.join("chain")).unwrap();
        let base = root.to_str().unwrap();
        assert_eq!(
            resolve(&format!("{base}/link/../x")).unwrap(),
            format!("{base}/real/x")
        );
        assert_eq!(
            resolve(&format!("{base}/chain/missing/..")).unwrap(),
            format!("{base}/real/inner")
        );
        std::os::unix::fs::symlink("loop-b", root.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", root.join("loop-b")).unwrap();
        assert!(
            resolve(&format!("{base}/loop-a"))
                .unwrap_err()
                .starts_with("Symlink loop")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
