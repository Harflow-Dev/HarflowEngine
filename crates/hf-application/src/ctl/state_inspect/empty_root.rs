//! The one definition of an empty state root, and the names a store of either engine reserves.
//!
//! A root is empty when it has no entries other than this engine's own `store.lock` and
//! `io.lock`, each a regular file. Anything else is a root this engine did not make and must
//! not write into, including the other engine's lock and layout names. Every classifier that
//! decides between "empty" and "unmarked non-empty" (`state-inspect`, the reads, the run path
//! and recovery evidence) goes through `root_is_empty`.
use hf_domain::ctl::inspect::{EntryKind, RootEntry};

/// The lock files this engine creates in every root it initializes.
pub const OWN_LOCKS: [&str; 2] = ["store.lock", "io.lock"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyVerdict {
    /// Nothing but regular `store.lock` and `io.lock` files.
    Empty,
    /// Any other entry, or a listing that was cut short.
    NotEmpty,
    /// One of this engine's own lock names exists and is not a regular file.
    InvalidMarker,
}

/// Classifies a root's top-level listing. `truncated` says the listing is incomplete, so
/// the root cannot be shown empty.
pub fn root_is_empty(entries: &[RootEntry], truncated: bool) -> EmptyVerdict {
    let mut stray = truncated;
    for entry in entries {
        if OWN_LOCKS.contains(&entry.name.as_str()) {
            if entry.kind != EntryKind::File {
                return EmptyVerdict::InvalidMarker;
            }
        } else {
            stray = true;
        }
    }
    if stray {
        EmptyVerdict::NotEmpty
    } else {
        EmptyVerdict::Empty
    }
}

/// Names that say a root holds, or held, a store of either engine. Recovery never treats a
/// root carrying one of them as having no owner rows to read.
pub fn reserved_store_name(name: &str) -> bool {
    const PREFIXES: [&str; 12] = [
        "store.sqlite3",
        "store.identity",
        "store.watermark",
        "store.fence",
        "store.wal-acceptance",
        "store.recovery",
        ".harflow-store.json",
        ".harflow-recovery.json",
        "workflow-",
        "workflows",
        ".harflow-store.lock",
        "tasks",
    ];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> RootEntry {
        RootEntry {
            name: name.into(),
            kind,
            empty_directory: false,
        }
    }

    #[test]
    fn only_own_regular_locks_are_empty() {
        assert_eq!(root_is_empty(&[], false), EmptyVerdict::Empty);
        let locks = [
            entry("store.lock", EntryKind::File),
            entry("io.lock", EntryKind::File),
        ];
        assert_eq!(root_is_empty(&locks, false), EmptyVerdict::Empty);
        assert_eq!(root_is_empty(&locks, true), EmptyVerdict::NotEmpty);
        let python = [entry(".harflow-store.lock", EntryKind::File)];
        assert_eq!(root_is_empty(&python, false), EmptyVerdict::NotEmpty);
        let lock_directory = [entry("store.lock", EntryKind::Directory)];
        assert_eq!(
            root_is_empty(&lock_directory, false),
            EmptyVerdict::InvalidMarker
        );
    }

    #[test]
    fn reserved_names_cover_both_engines() {
        for name in [
            "store.sqlite3-shm",
            "store.identity",
            "store.recovery.tmp",
            ".harflow-store.json.pending",
            ".harflow-recovery.json",
            "workflow-runs",
            "tasks",
        ] {
            assert!(reserved_store_name(name), "{name}");
        }
        for name in ["store.lock", "io.lock", "notes.txt", "stray"] {
            assert!(!reserved_store_name(name), "{name}");
        }
    }
}
