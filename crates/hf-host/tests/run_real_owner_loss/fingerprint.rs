//! Recursive state-root fingerprints for the read-only projection test.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

type Fingerprint = Vec<(PathBuf, u128, Vec<u8>)>;

pub(super) fn collect(root: &Path) -> Fingerprint {
    fn visit(root: &Path, relative: &Path, entries: &mut Vec<(PathBuf, u128, Vec<u8>)>) {
        let path = root.join(relative);
        let metadata = fs::symlink_metadata(&path).unwrap();
        let mtime = metadata
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let bytes = if metadata.is_file() {
            fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        entries.push((relative.to_path_buf(), mtime, bytes));
        if metadata.is_dir() {
            let mut children: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            children.sort();
            for child in children {
                visit(root, &relative.join(child), entries);
            }
        }
    }
    let mut entries = Vec::new();
    visit(root, Path::new("."), &mut entries);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

pub(super) fn assert_unchanged(before: &Fingerprint, after: &Fingerprint, what: &str) {
    fn summary(entries: &Fingerprint) -> BTreeMap<PathBuf, (u128, usize, &[u8])> {
        entries
            .iter()
            .map(|(path, mtime, bytes)| (path.clone(), (*mtime, bytes.len(), bytes.as_slice())))
            .collect::<BTreeMap<_, _>>()
    }
    let (before_summary, after_summary) = (summary(before), summary(after));
    let paths: BTreeSet<_> = before_summary
        .keys()
        .chain(after_summary.keys())
        .cloned()
        .collect();
    let changes: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            let before = before_summary.get(&path);
            let after = after_summary.get(&path);
            match (before, after) {
                (
                    Some((before_mtime, before_len, before_bytes)),
                    Some((after_mtime, after_len, after_bytes)),
                ) => {
                    let is_shm = path.file_name().is_some_and(|name| name == "store.sqlite3-shm");
                    // SQLite's WAL-index read marks occupy bytes [100,120); a pinned
                    // read-only snapshot may refresh only those marks and the SHM mtime.
                    let bad_offsets = if is_shm {
                        differing_offsets(before_bytes, after_bytes, 100..120, 16)
                    } else {
                        Vec::new()
                    };
                    let changed = if is_shm {
                        before_len != after_len || !bad_offsets.is_empty()
                    } else {
                        before_mtime != after_mtime
                            || before_len != after_len
                            || before_bytes != after_bytes
                    };
                    changed.then(|| {
                        format!(
                            "{path:?}: mtime {before_mtime}->{after_mtime}, bytes {before_len}->{after_len}, content_changed={}, disallowed_offsets={bad_offsets:?}",
                            before_bytes != after_bytes
                        )
                    })
                }
                (None, Some((mtime, len, _))) => {
                    Some(format!("{path:?}: added, mtime {mtime}, bytes {len}"))
                }
                (Some((mtime, len, _)), None) => {
                    Some(format!("{path:?}: removed, mtime {mtime}, bytes {len}"))
                }
                _ => None,
            }
        })
        .collect();
    assert!(changes.is_empty(), "{what}: {changes:?}");
}

fn differing_offsets(
    before: &[u8],
    after: &[u8],
    excluded: std::ops::Range<usize>,
    limit: usize,
) -> Vec<usize> {
    (0..before.len().max(after.len()))
        .filter(|offset| !excluded.contains(offset) && before.get(*offset) != after.get(*offset))
        .take(limit)
        .collect()
}

pub(super) fn stable(root: &Path) -> Fingerprint {
    let end = Instant::now() + Duration::from_secs(3);
    let mut previous = collect(root);
    let mut equal = 0;
    while Instant::now() < end {
        let current = collect(root);
        if current == previous {
            equal += 1;
            if equal == 3 {
                return current;
            }
        } else {
            previous = current;
            equal = 0;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("state root did not quiesce before read-only fingerprint")
}

/// A fingerprint that stayed equal for the whole `quiet` period.
pub(super) fn stable_for(root: &Path, quiet: Duration) -> Fingerprint {
    let end = Instant::now() + Duration::from_secs(15);
    let mut previous = collect(root);
    let mut since = Instant::now();
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        let current = collect(root);
        if current != previous {
            previous = current;
            since = Instant::now();
        } else if since.elapsed() >= quiet {
            return current;
        }
    }
    panic!("state root did not stay quiet for {quiet:?}")
}
