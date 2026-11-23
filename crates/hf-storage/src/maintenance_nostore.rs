//! The `NoStore` evidence basis: the held root holds no store of either engine.
//!
//! Decided from one bounded listing of the root, under the session's exclusive locks. It
//! applies only when the root is not empty (`root_is_empty`), the listing is complete, and
//! no reserved store name is present; anything else keeps the `Unreadable` basis, which
//! refuses as `ambiguous_owner`. A root with no store has no owner rows to read.
use crate::Result;
use hf_application::ctl::state_inspect::{EmptyVerdict, reserved_store_name, root_is_empty};
use hf_domain::ctl::inspect::{EntryKind, RootEntry};
use std::path::Path;

/// The listing bound, the same as the lease-free observer's.
const ENTRY_LIMIT: usize = 256;

/// Whether `root` is a non-empty root with a complete listing and no reserved name.
pub(crate) fn holds_no_store(root: &Path) -> Result<bool> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(root)? {
        if entries.len() == ENTRY_LIMIT {
            return Ok(false);
        }
        let item = item?;
        let kind = match item.file_type()? {
            kind if kind.is_file() => EntryKind::File,
            kind if kind.is_dir() => EntryKind::Directory,
            _ => EntryKind::Other,
        };
        entries.push(RootEntry {
            name: item.file_name().to_string_lossy().into_owned(),
            kind,
            empty_directory: false,
        });
    }
    let verdict = root_is_empty(&entries, false);
    Ok(verdict != EmptyVerdict::Empty
        && !entries.iter().any(|entry| reserved_store_name(&entry.name)))
}
