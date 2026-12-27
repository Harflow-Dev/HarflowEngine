#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Internal fixture storage only. No product state or public engine API.
//!
//! Paths must be cooperatively managed. Metadata checks reject observed replacement
//! and symlinks; they do not provide atomic nofollow protection against hostile races.
mod binding;
mod dispatch_binding;
mod event_checks;
mod event_fixture;
mod event_read;
mod event_render;
mod event_scan;
mod event_writer;
pub use event_fixture::EventFixture;
pub use event_writer::{EVENT_BODY_LIMIT, EVENT_KIND_LIMIT, EVENT_LINE_LIMIT, EventAppend};
mod checkpoint;
mod connection;
mod initialize;
pub use initialize::initialize_files;
mod recovery_initialize;
mod runtime_init;
pub use checkpoint::Checkpoint;
pub use recovery_initialize::RecoveryInitializer;
mod operations;
mod ownership;
mod ownership_codec;
mod ownership_port;
mod ownership_read;
mod ownership_release;
mod ownership_schema;
mod ownership_write;
mod statistics_index;
pub use statistics_index::{
    STATISTICS_INDEX_MAX_BYTES, StatisticsIndexKey, StatisticsIndexPage, StatisticsIndexPublish,
    StatisticsIndexRow, StatisticsIndexView, StatisticsSourceStamp,
};
mod survivor_evidence;
mod task_fixture;
mod task_page;
mod task_query;
mod task_read;
mod write_tx;
pub use task_fixture::TaskFixture;
pub use task_read::TaskReadSession;
mod maintenance;
mod maintenance_copy;
mod maintenance_evidence;
mod maintenance_nostore;
mod maintenance_proposal;
mod maintenance_rows;
mod qualify;
mod survey;
pub use maintenance::{LOCK_BUDGET, LOCK_RETRY, MaintenanceSession, SessionRequest};
pub use maintenance_evidence::EvidenceBounds;
mod io_wait;
mod recovery_copy;
mod scan;
#[cfg(test)]
mod task_query_tests;
#[cfg(test)]
mod tests;
mod wal;
mod wal_acceptance;
mod wal_idle;
mod wal_owner;
pub use io_wait::{IO_POLL, IO_RESERVE};
pub use wal_owner::{
    CheckpointPolicy, HARD_LIVE_LOG, JOURNAL_SIZE_LIMIT, MAINTENANCE_BUDGET, Maintenance,
    PASSIVE_AFTER, PASSIVE_COPY_BUDGET, SyncAllFlush, WalMaintenance, WriterOptions,
};
mod fence;
mod recovery_gate;
pub use recovery_gate::write_recovery_record;
mod small_file;
mod verify;
mod watermark;
mod writer_open;
use binding::Binding;
use hf_application::lease::{LeaseError, LeaseGuard, LeasePort};
use rusqlite::Connection;
use std::{
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Instant,
};
pub use verify::{RECORD_BUDGET, VERIFY_PERIOD, Verification};
pub use writer_open::{probe, probe_with_deadline};

pub const SCHEMA_VERSION: u32 = 14;
pub const APPLICATION_ID: u32 = 1_212_560_210;
#[derive(Debug)]
pub enum Error {
    ResourceLedger(hf_domain::resource_ledger::Error),
    MalformedResourceLedger,
    Conversation(hf_domain::conversation::Error),
    TaskWatchUnavailable,
    StatisticsIndexUnavailable,
    InvalidOwnership,
    SessionAlreadyRecorded,
    OwnershipConflict,
    StaleOwnership,
    OwnershipUnavailable,
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    InvalidRoot,
    Replaced,
    Incompatible,
    FutureSchema,
    Busy,
    DeadlineExceeded,
    LimitExceeded,
    CommitOutcomeUnknown,
    /// The workflow definition catalog is over, or would cross, its size bound.
    CatalogLimitExceeded {
        max_definitions: u64,
        max_bytes: u64,
    },
    NeedsCheckpoint,
    WalMissing,
    /// `store.fence` names this generation: a whole-store check failed. Writer open,
    /// every commit and every read refuse; it is not retried (clearing is E2-B).
    Fenced,
    /// The verifier found corruption but could not record `store.fence`: `io.lock` was not
    /// taken within `RECORD_BUDGET`, or writing, renaming, flushing or reading back the
    /// fence failed (the boxed error is that cause). Nothing records the failure and the
    /// due time is unchanged, so the next due check repeats the scan.
    FenceUnrecorded(Box<Error>),
    /// `store.watermark` records a commit the database does not hold: acknowledged commits
    /// were lost (for example a restored or truncated `-wal`), or `store.fence` records
    /// that loss as `commit_lost`. Writer open, recover, probe, every commit and every read
    /// refuse; writer open, recover, commit and the verifier also record the fence.
    CommitLost,
    /// `store.recovery` names a `pending` state recovery: every store opener refuses
    /// until that recovery commits (`hf_domain::ctl::state_recovery`).
    RecoveryInterrupted,
    /// A watermark write or flush failed on this handle, so it takes no further write.
    /// Reads and checkpoints on it continue; reopening the store is legal.
    WatermarkUnrecorded,
    /// Raised only by the read session: the database application id is not ours.
    ForeignStore,
    /// Raised only by the read session: the marker names an older schema.
    UnsupportedLayout,
    /// Raised only by the read session: the named file could not be used.
    ReadUnavailable(&'static str),
    /// Raised only by the ctl task reads: a stored row does not decode.
    MalformedRow,
    TaskReadUnavailable,
    InvalidTaskQuery,
    StaleTaskCursor,
    EventReadUnavailable,
    InvalidEventQuery,
    ExpiredEventCursor,
    /// The task writer: a task with this id already exists, valid or damaged.
    TaskExists,
    /// The task writer: no valid task with this id exists.
    TaskMissing,
    /// The event writer: an event's seq is not above the last valid record's.
    EventOutOfOrder,
    /// The event writer: the stream stores an EOF seq, so its task finished and appends are refused.
    EventStreamClosed,
    /// The artifact writer: the task's recorded status is terminal, so a caller can no longer
    /// register a reference.
    TaskFinished,
    /// The artifact writer: the caller's admission guard refused inside the transaction, so
    /// nothing was committed; the guard holds the reason.
    AdmissionRefused,
    /// The artifact writer: the serialized manifest would exceed its byte bound with the new
    /// item (the 100-item cap is `LimitExceeded`).
    ManifestFull,
    /// Fixture writers only: the task already exists.
    FixtureConflict,
    /// Fixture writers only: the task or its log does not exist, or an append
    /// targets a damaged task, whose stream facts have no source.
    FixtureMissing,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::FenceUnrecorded(cause) => Some(cause.as_ref()),
            Self::Io(error) => Some(error),
            Self::Sqlite(error) => Some(error),
            _ => None,
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub generation: String,
    pub schema_version: u32,
}
/// The default per-read byte budget of `Limits`.
pub const DEFAULT_MAX_BYTES: usize = 1_048_576;
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_rows: usize,
    pub max_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rows: 128,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}
#[derive(Debug, Clone)]
pub enum Mutation {
    Insert { key: String, value: Vec<u8> },
    Put { key: String, value: Vec<u8> },
    Delete { key: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub key: String,
    pub value: Vec<u8>,
}
pub struct Store {
    connection: Mutex<Connection>,
    binding: Binding,
    identity: Identity,
    limits: Limits,
    options: WriterOptions,
    /// Set when a watermark write or flush failed; every later write refuses.
    poisoned: AtomicBool,
    /// `Maintenance::Idle` state shared by the idle tick and the commit-path fallback.
    idle: Mutex<wal_idle::State>,
    _claim: Box<dyn LeaseGuard>,
}
impl Store {
    /// `initialize_fixture_with(.., WriterOptions::suppressed())`.
    pub fn initialize_fixture(
        root: impl AsRef<Path>,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
    ) -> Result<Self> {
        Self::initialize_fixture_with(root, limits, deadline, leases, WriterOptions::suppressed())
    }
    /// Creates the root, the database at sequence 0, `store.watermark` at sequence 0
    /// (flushed through `options.flush`, then the directory), and last the marker
    /// (flushed, then the directory). A crash before the marker leaves an unmarked root.
    /// The returned handle is opened with `options`.
    pub fn initialize_fixture_with(
        root: impl AsRef<Path>,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
        options: WriterOptions,
    ) -> Result<Self> {
        Self::initialize_new(root.as_ref(), limits, deadline, leases, options)
    }
    fn initialize_new(
        root: &Path,
        limits: Limits,
        deadline: Instant,
        leases: Arc<dyn LeasePort>,
        options: WriterOptions,
    ) -> Result<Self> {
        runtime_init::create_root(root, deadline)?;
        runtime_init::initialize_leased(root, None, deadline, &leases, &options, &|| true)?;
        Self::open_with(root, limits, deadline, leases, options)
    }
    pub fn identity(&self) -> &Identity {
        &self.identity
    }
}
fn lease_error(error: LeaseError) -> Error {
    match error {
        LeaseError::Busy => Error::Busy,
        LeaseError::DeadlineExceeded => Error::DeadlineExceeded,
        LeaseError::LimitExceeded => Error::LimitExceeded,
        LeaseError::Invalid => Error::InvalidRoot,
        LeaseError::Replaced => Error::Replaced,
        LeaseError::Unavailable => Error::Io(std::io::Error::other("lease unavailable")),
    }
}
mod task_watch;
mod watch_errors;
mod watch_meta;
pub use task_watch::{OpenWatch, WatchSession};
mod watch_control;
pub use watch_control::RealWatchControl;

mod chain_stops;
mod launch_attempts;
mod pending_reads;
pub use chain_stops::ChainStop;
pub use launch_attempts::LaunchRow;

mod capture;
mod capture_codec;
mod capture_read;
mod capture_schema;

mod read_context;
mod read_refusal;
mod store_failure;
pub use store_failure::store_failure;
mod read_session;
pub use read_refusal::ReadRefusal;
pub use read_session::{LEASE_BUDGET, READ_BUDGET, ReadSession};
mod caller_scan;
mod feed_reads;
mod history_reads;
mod recent_reads;
mod snapshot;
pub mod statements;
mod task_catalog;
pub use snapshot::TaskSnapshot;
mod recovery;
mod recovery_events;
pub use recovery::RecoveryReadSession;

mod owner_port;

mod root_hold;
pub use root_hold::RootHold;
mod participant;
pub use participant::ParticipantIdentity;
mod digest;
pub use digest::{DigestSizeLimit, Sha256Digest, Sha256Stream};

mod conversation;
pub use conversation::FreshGrant;
mod conversation_codec;
mod conversation_data;
mod conversation_ledger;
mod conversation_rows;
pub use conversation_ledger::ConversationLedger;
pub use conversation_rows::MAX_BINDING_BYTES;

mod fixture_events;
mod fixture_extras;
mod fixture_schema;
mod fixture_task;
pub use fixture_events::FixtureLine;
pub use fixture_extras::{FixtureArtifact, FixturePlan};
pub use fixture_task::{FixtureFacts, FixtureProcess, FixturePrompt, FixtureTask};
mod artifact_writer;
mod task_republish;
mod task_writer;
pub use artifact_writer::{
    ARTIFACT_ITEMS_LIMIT, ARTIFACT_LABELS_LIMIT, ARTIFACT_TEXT_LIMIT, Guard, MANIFEST_BYTES_LIMIT,
    ManifestLengths, Registered, Registrant,
};
pub use task_republish::Republished;
pub use task_writer::{
    FACT_TEXT_LIMIT, PROMPT_BLOB_LIMIT, PROMPT_PREVIEW_CHARS, REPO_PATH_LIMIT,
    TASK_PROJECTION_BYTES, TITLE_LIMIT, TaskCreate, TaskFacts, TaskProcess,
};

/// Whether `root` holds a readable store marker for this schema. Reads one file and
/// opens nothing else; a missing, unreadable or foreign marker is `false`.
pub fn marker_is_current(root: impl AsRef<Path>) -> bool {
    let marker = root.as_ref().join("store.identity");
    std::fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
        && wal::read_marker_at(root.as_ref(), true).is_ok()
}

mod cancel_request;
mod workflow_definitions;
mod workflow_definitions_write;
pub use workflow_definitions::{
    CatalogTotals, Change, DefinitionReadRows, MAX_CATALOG_BYTES, MAX_CATALOG_DEFINITIONS, Put,
    StoredDefinition,
};
pub use workflow_definitions_write::DefinitionRows;
mod cancel_target;
mod lifecycle_codec;
mod lifecycle_write;
mod session_publication;
mod task_lifecycle;

mod lifecycle_read;

pub use hf_application::task_lifecycle::SessionPublication;
pub use task_lifecycle::LifecycleEventPublication;

mod lifecycle_invariants;

mod spawn_initial;
mod task_runtime;
pub use task_runtime::SpawnPublication;

mod runtime_acceptance;

mod runtime_eof_result;
mod runtime_terminal;
pub use runtime_eof_result::EofResultPublication;
pub use runtime_terminal::TerminalPublication;

mod runtime_callers;

mod runtime_refusal;

mod resource_ledger;
mod resource_rows;
mod resource_schema;

mod quota_capture;
