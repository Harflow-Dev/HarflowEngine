//! Ids of started calls and completed file changes, staged per line.
use serde_json::Value;
use std::collections::HashSet;

/// Bound on the stored key text of both sets. An id that does not fit is not remembered.
const ID_BYTES: usize = 1 << 20;

/// Compared as JSON text, which keeps `"1"`, `1` and `1.0` apart.
#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) enum Key {
    Text(String),
    Scalar(String),
}

impl Key {
    pub(super) fn from_scalar(value: &Value) -> Self {
        match value {
            Value::String(text) => Self::Text(text.clone()),
            scalar => Self::Scalar(scalar.to_string()),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Text(text) | Self::Scalar(text) => text.len(),
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Set {
    Started,
    Completed,
}

#[derive(Default)]
pub(super) struct Ids {
    committed: HashSet<(Set, Key)>,
    staged: HashSet<(Set, Key)>,
    committed_bytes: usize,
    staged_bytes: usize,
}

impl Ids {
    pub(super) fn contains(&self, set: Set, key: &Key) -> bool {
        self.contains_entry(&(set, key.clone()))
    }

    fn contains_entry(&self, entry: &(Set, Key)) -> bool {
        self.staged.contains(entry) || self.committed.contains(entry)
    }

    pub(super) fn file_paths(&self, set: Set, prefix: &str) -> HashSet<&str> {
        self.committed
            .iter()
            .chain(&self.staged)
            .filter_map(|(entry_set, key)| match key {
                Key::Text(text) if *entry_set == set => text
                    .strip_prefix(prefix)
                    .and_then(|suffix| suffix.strip_prefix(':')),
                _ => None,
            })
            .collect()
    }

    pub(super) fn stage(&mut self, set: Set, key: Key) {
        let bytes = key.len();
        let entry = (set, key);
        if bytes <= ID_BYTES - self.committed_bytes - self.staged_bytes
            && !self.contains_entry(&entry)
        {
            self.staged.insert(entry);
            self.staged_bytes += bytes;
        }
    }

    pub(super) fn commit(&mut self) {
        self.committed.extend(self.staged.drain());
        self.committed_bytes += std::mem::take(&mut self.staged_bytes);
    }

    pub(super) fn rollback(&mut self) {
        self.staged.clear();
        self.staged_bytes = 0;
    }
}
