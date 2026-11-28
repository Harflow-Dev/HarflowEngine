//! Task-list watch source over a read session: one short read transaction per poll.
//!
//! The session's shared lease outlives each poll, so a watcher holds the lease across its wait
//! without holding a read transaction, `io.lock` or a checkpoint back.
use super::ReadSession;
use crate::Result;
use sha2::{Digest, Sha256};
use std::time::Instant;

impl ReadSession {
    /// The task-list revision, read in its own transaction under `deadline`.
    pub(crate) fn watch_revision(&self, deadline: Instant) -> Result<i64> {
        self.read(deadline, |_, db| crate::watch_meta::revision(db))
    }

    /// The opaque root token: the first 32 hex digits of the SHA-256 of the canonical root path.
    pub(crate) fn root_key(&self) -> Result<String> {
        let root = std::fs::canonicalize(self.binding.root())?;
        self.binding.check()?;
        let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
        Ok(format!("{digest:x}")[..32].to_owned())
    }
}
