//! Initialization of a Rust-owned runtime namespace: a missing root, or an existing root
//! the caller found empty.
//!
//! Both paths take `store.lock` and `io.lock` exclusively, create the fixed store files
//! (`initialize_leased`, shared with `Store::initialize_fixture_with`), release the leases,
//! then open the store and publish its empty `task_dataset` row (`ensure_task_dataset`,
//! idempotent, shared with a run that finds a marked store without one). A lease or a write
//! that is `Busy` in that last stage is retried until the deadline, so the process that
//! created the files normally also publishes the row.
use crate::{
    Error, LOCK_RETRY, Limits, Result, Store, WriterOptions, binding::Binding, connection,
    initialize, lease_error, write_tx,
};
use hf_application::lease::{LeaseMode, LeasePort};
use hf_domain::capture::FileIdentity;
use std::{path::Path, sync::Arc, time::Instant};

/// Creates the private root directory (it must not exist) after the parent checks.
pub(crate) fn create_root(root: &Path, deadline: Instant) -> Result<()> {
    connection::check_deadline(deadline)?;
    Binding::validate_parent(root)?;
    initialize::create_private_root(root).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::InvalidRoot
        } else {
            error.into()
        }
    })
}

/// Takes both leases exclusively (creating the lock files when absent), then, when the
/// root is the one `expected` names and `empty` agrees, creates the store files and
/// releases the leases. `Ok(false)` means `empty` declined; the lock files stay.
pub(crate) fn initialize_leased(
    root: &Path,
    expected: Option<&FileIdentity>,
    deadline: Instant,
    leases: &Arc<dyn LeasePort>,
    options: &WriterOptions,
    empty: &dyn Fn() -> bool,
) -> Result<bool> {
    let claim = leases
        .acquire(
            &root.join("store.lock"),
            LeaseMode::Exclusive,
            true,
            deadline,
        )
        .map_err(lease_error)?;
    let io = leases
        .acquire(&root.join("io.lock"), LeaseMode::Exclusive, true, deadline)
        .map_err(lease_error)?;
    let binding = Binding::capture(root, false, leases.clone())?;
    if expected.is_some_and(|expected| !binding.root_matches(expected)) {
        return Err(Error::Replaced);
    }
    if !empty() {
        return Ok(false);
    }
    initialize::new_root_files(root, options.flush.as_ref(), deadline, &|| {
        binding.check_root()
    })?;
    binding.check_root()?;
    drop(io);
    drop(claim);
    Ok(true)
}

/// Retries `Busy` every `LOCK_RETRY` until `deadline`; any other result is final.
fn until_deadline<T>(deadline: Instant, mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    loop {
        match attempt() {
            Err(Error::Busy) if Instant::now() + LOCK_RETRY < deadline => {
                std::thread::sleep(LOCK_RETRY);
            }
            other => return other,
        }
    }
}

impl Store {
    /// Initializes a new Rust-owned namespace with authoritative empty catalog coverage.
    /// Existing roots always refuse; the caller supplies its accepted durability adapter.
    pub fn initialize_runtime(
        root: impl AsRef<Path>,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
        options: WriterOptions,
    ) -> Result<Self> {
        let root = root.as_ref();
        create_root(root, deadline)?;
        initialize_leased(root, None, deadline, &leases, &options, &|| true)?;
        Self::open_runtime(root, limits, deadline, leases, options)
    }

    /// Initializes an existing root as a runtime namespace. The caller has opened the root
    /// as a private directory and passes its identity as `expected`; storage re-checks it
    /// under both exclusive leases. `empty` runs under those leases and must say whether
    /// the root is still empty; when it says no, nothing is created and the result is
    /// `None`. A `Busy` lease is returned to the caller, who classifies again.
    pub fn initialize_runtime_in_place(
        root: impl AsRef<Path>,
        expected: &FileIdentity,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
        options: WriterOptions,
        empty: &dyn Fn() -> bool,
    ) -> Result<Option<Store>> {
        let root = root.as_ref();
        connection::check_deadline(deadline)?;
        Binding::validate_parent(root)?;
        if !initialize_leased(root, Some(expected), deadline, &leases, &options, empty)? {
            return Ok(None);
        }
        Self::open_runtime(root, limits, deadline, leases, options).map(Some)
    }

    /// Opens the freshly initialized store and publishes the dataset row through the
    /// normal write path, so the sequence and `store.watermark` agree.
    fn open_runtime(
        root: &Path,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
        options: WriterOptions,
    ) -> Result<Self> {
        let store = until_deadline(deadline, || {
            Self::open_with(root, limits, deadline, leases.clone(), options.clone())
        })?;
        until_deadline(deadline, || store.ensure_task_dataset(deadline))?;
        Ok(store)
    }

    /// Publishes the empty `task_dataset` row unless it exists. The existence check is the
    /// first statement of the write transaction, so racing callers (the initializer and a
    /// run that found the marked store without a row) leave exactly one row, and the loser
    /// is a no-op that advances nothing. It publishes nothing: a generation rotation would
    /// require the row.
    pub fn ensure_task_dataset(&self, deadline: Instant) -> Result<()> {
        self.write_unless(deadline, write_tx::Publish::Nothing, None, |tx| {
            let present: bool =
                tx.query_row("SELECT EXISTS(SELECT 1 FROM task_dataset)", [], |row| {
                    row.get(0)
                })?;
            if present {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO task_dataset VALUES(1,1,lower(hex(randomblob(16))),1,1,1)",
                [],
            )?;
            Ok(Some(()))
        })?;
        Ok(())
    }

    /// Whether the `task_dataset` row exists. A marked store without it is still being
    /// initialized by the process that created it (or was never given one).
    pub fn task_dataset_present(&self, deadline: Instant) -> Result<bool> {
        let connection = self.admit(deadline)?;
        Ok(crate::task_read::dataset_optional(&connection)?.is_some())
    }
}
