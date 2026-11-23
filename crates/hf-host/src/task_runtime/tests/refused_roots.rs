//! The roots a run must refuse at the open stage, one per reason, as files on disk.
use super::open_stage::private_dir;
use hf_domain::ctl::inspect::{InspectReason, InspectStatus};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The roots a run must refuse, each with the reason `state-inspect` and the reads give.
pub(super) fn refused_roots(base: &Path) -> Vec<Row> {
    let make = |name: &str, files: &[(&str, Vec<u8>)]| {
        let root = base.join(name);
        private_dir(&root);
        for (file, bytes) in files {
            fs::write(root.join(file), bytes).unwrap();
        }
        root
    };
    let lock_directory = base.join("lock-directory");
    private_dir(&lock_directory);
    fs::create_dir(lock_directory.join("store.lock")).unwrap();
    let mut rows = refused_unmarked(base, &make);
    rows.extend(refused_stores(base, &make, lock_directory));
    rows
}
pub(super) type Row = (&'static str, PathBuf, InspectStatus, InspectReason);
type Make<'a> = dyn Fn(&str, &[(&str, Vec<u8>)]) -> PathBuf + 'a;
fn refused_unmarked(base: &Path, make: &Make<'_>) -> Vec<Row> {
    let _ = base;
    let incompatible = InspectStatus::Incompatible;
    vec![
        (
            "stray file",
            make("stray", &[("stray.txt", b"x".to_vec())]),
            incompatible,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "python lock name",
            make("python-lock", &[(".harflow-store.lock", Vec::new())]),
            incompatible,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "python pending marker",
            make(
                "python-pending",
                &[(".harflow-store.json.pending", b"{}".to_vec())],
            ),
            incompatible,
            InspectReason::UnmarkedNonempty,
        ),
        (
            "legacy directories",
            {
                let root = make("legacy", &[]);
                for name in [
                    "workflows",
                    "workflow-runs",
                    "workflow-leases",
                    "workflow-owners",
                ] {
                    fs::create_dir(root.join(name)).unwrap();
                }
                root
            },
            incompatible,
            InspectReason::UnmarkedNonempty,
        ),
    ]
}
fn refused_stores(base: &Path, make: &Make<'_>, lock_directory: PathBuf) -> Vec<Row> {
    const GENERATION: &str = "0123456789abcdef0123456789abcdef";
    let _ = base;
    let identity = |version: u32| format!("harflow-storage-2\n{version}\n{GENERATION}\n");
    let incompatible = InspectStatus::Incompatible;
    let schema = hf_storage::SCHEMA_VERSION;
    let mut foreign_header = vec![0u8; 128];
    foreign_header[..16].copy_from_slice(b"SQLite format 3\0");
    foreign_header[68..72].copy_from_slice(&0xdead_beef_u32.to_be_bytes());
    vec![
        (
            "own lock as a directory",
            lock_directory,
            incompatible,
            InspectReason::InvalidMarker,
        ),
        (
            "malformed identity",
            make("malformed", &[("store.identity", b"garbage\n".to_vec())]),
            incompatible,
            InspectReason::InvalidMarker,
        ),
        (
            "foreign database",
            make(
                "foreign",
                &[
                    ("store.identity", identity(schema).into_bytes()),
                    ("store.sqlite3", foreign_header),
                ],
            ),
            incompatible,
            InspectReason::ForeignStore,
        ),
        (
            "newer identity",
            make(
                "newer",
                &[("store.identity", identity(schema + 1).into_bytes())],
            ),
            incompatible,
            InspectReason::NewerStore,
        ),
        (
            "older identity",
            make(
                "older",
                &[("store.identity", identity(schema - 1).into_bytes())],
            ),
            incompatible,
            InspectReason::UnsupportedLayout,
        ),
        (
            "unqualified journal",
            make("journal", &[(".harflow-recovery.json", b"{}".to_vec())]),
            incompatible,
            InspectReason::RecoveryInterrupted,
        ),
        (
            "unparseable journal",
            make(
                "garbage-journal",
                &[(".harflow-recovery.json", b"not json".to_vec())],
            ),
            incompatible,
            InspectReason::InfrastructureUnavailable,
        ),
    ]
}
