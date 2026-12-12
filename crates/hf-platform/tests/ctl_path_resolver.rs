#![cfg(unix)]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `FsPathResolver` follows Python's non-strict `Path.resolve()`: the existing prefix is
//! resolved through links, the missing remainder is lexical.
use hf_application::workflow::ports::PathResolver;
use hf_platform::ctl::path_resolver::FsPathResolver;
use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("hf-resolver-{}-{number}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("real/inner")).unwrap();
        // The temporary directory is itself a link on macOS.
        Self(fs::canonicalize(&base).unwrap())
    }

    fn at(&self, tail: &str) -> String {
        format!("{}/{tail}", self.0.display())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn resolve(path: &str) -> Result<String, String> {
    FsPathResolver.resolve_absolute(path)
}

#[test]
fn missing_components_are_kept_lexically() {
    let tree = Tree::new();
    assert_eq!(resolve(&tree.at("none")).unwrap(), tree.at("none"));
    assert_eq!(
        resolve(&tree.at("none/deeper/file")).unwrap(),
        tree.at("none/deeper/file")
    );
    assert_eq!(
        resolve(&tree.at("real/missing/")).unwrap(),
        tree.at("real/missing")
    );
    assert_eq!(
        resolve(&tree.at("real//./inner")).unwrap(),
        tree.at("real/inner")
    );
}

#[test]
fn dot_dot_after_a_missing_component_is_lexical() {
    let tree = Tree::new();
    assert_eq!(resolve(&tree.at("none/../real")).unwrap(), tree.at("real"));
    assert_eq!(resolve(&tree.at("none/a/../../x")).unwrap(), tree.at("x"));
    assert_eq!(
        resolve(&tree.at("real/none/../inner")).unwrap(),
        tree.at("real/inner")
    );
    // Above the root stays at the root.
    assert_eq!(resolve("/../..").unwrap(), "/");
}

#[test]
fn a_symlinked_prefix_resolves_before_the_remainder() {
    let tree = Tree::new();
    symlink(tree.at("real/inner"), tree.0.join("link")).unwrap();
    symlink("link", tree.0.join("chain")).unwrap();
    symlink("real", tree.0.join("relative")).unwrap();
    assert_eq!(
        resolve(&tree.at("link/missing/file")).unwrap(),
        tree.at("real/inner/missing/file")
    );
    assert_eq!(
        resolve(&tree.at("chain/x")).unwrap(),
        tree.at("real/inner/x")
    );
    assert_eq!(
        resolve(&tree.at("relative/inner")).unwrap(),
        tree.at("real/inner")
    );
    // `..` after a link goes up from the link's target, not from the link's directory.
    assert_eq!(resolve(&tree.at("link/../x")).unwrap(), tree.at("real/x"));
    // A link to a missing target keeps its target lexically.
    symlink(tree.at("nowhere/there"), tree.0.join("dangling")).unwrap();
    assert_eq!(
        resolve(&tree.at("dangling/file")).unwrap(),
        tree.at("nowhere/there/file")
    );
}

#[test]
fn different_spellings_of_one_place_resolve_to_one_text() {
    let tree = Tree::new();
    symlink(tree.at("real"), tree.0.join("alias")).unwrap();
    let spellings = [
        tree.at("real/inner/new"),
        tree.at("alias/inner/new"),
        tree.at("alias/./inner//new/"),
        tree.at("alias/inner/gone/../new"),
        tree.at("real/../alias/inner/new"),
    ];
    let resolved: std::collections::BTreeSet<_> = spellings
        .iter()
        .map(|path| resolve(path).unwrap())
        .collect();
    assert_eq!(resolved, [tree.at("real/inner/new")].into_iter().collect());
}

#[test]
fn a_symlink_loop_is_an_error_that_names_the_path() {
    let tree = Tree::new();
    symlink("loop-b", tree.0.join("loop-a")).unwrap();
    symlink("loop-a", tree.0.join("loop-b")).unwrap();
    symlink("self", tree.0.join("self")).unwrap();
    for path in ["loop-a", "loop-b", "self", "loop-a/inside"] {
        let error = resolve(&tree.at(path)).unwrap_err();
        assert!(error.starts_with("Symlink loop from "), "{path}: {error}");
    }
}

#[test]
fn only_absolute_paths_without_nul_bytes_are_resolved() {
    assert_eq!(resolve("/a\0b"), Err("embedded null byte".to_string()));
    assert!(
        resolve("relative/path")
            .unwrap_err()
            .contains("not absolute")
    );
    assert!(resolve("").is_err());
}
