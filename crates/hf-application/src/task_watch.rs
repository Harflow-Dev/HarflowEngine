//! Authority-first internal fixture watch ports. No operating-system caller proof.
use crate::{
    ctl::task_reads::StoreFailure,
    task_read::{Authority, TaskAuthorityPort},
};
use hf_domain::{
    task_read::AuthorizedScope,
    task_watch::{WatchCursor, WatchRequest, WatchResult},
};
use std::time::Instant;
/// The messages of a refused cursor, as the contract owner words them.
pub mod cursor_message {
    pub const SIZE: &str = "Cursor must be a UTF-8 string of at most 2048 bytes";
    pub const ENCODING: &str = "Cursor is not valid base64 JSON";
    pub const FIELDS: &str = "Cursor fields are malformed";
    pub const ROOT: &str = "Cursor belongs to another selected root";
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WatchError {
    Preparing,
    Refused,
    InvalidWait,
    /// A cursor the watch refuses; the text is one of `cursor_message`.
    InvalidCursor(&'static str),
    StateBusy,
    /// The store cannot be read; carries the failure the read path would report for it.
    StateIncompatible(StoreFailure),
    Cancelled,
    DeadlineExceeded,
    ControlUnavailable,
}
pub trait WatchCodecPort {
    fn decode(&self, raw: &str, expected_root: &str) -> Result<WatchCursor, WatchError>;
    fn encode(&self, cursor: &WatchCursor) -> Result<String, WatchError>;
}
pub trait WatchControl {
    fn now(&self) -> Instant;
    fn check(&self) -> Result<(), WatchError>;
    /// Wait until target or an error; non-cancelled spurious wakes must not return early.
    fn wait_until(&self, target: Instant) -> Result<(), WatchError>;
}
pub trait TaskWatchPort {
    fn execute(&self, request: &WatchRequest, deadline: Instant)
    -> Result<WatchResult, WatchError>;
}
impl<T: TaskWatchPort + ?Sized> TaskWatchPort for &T {
    fn execute(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        (**self).execute(request, deadline)
    }
}
pub struct TaskWatcher<A, R> {
    authority: A,
    repository: R,
}
impl<A: TaskAuthorityPort, R: TaskWatchPort> TaskWatcher<A, R> {
    pub fn new(authority: A, repository: R) -> Self {
        Self {
            authority,
            repository,
        }
    }
    pub fn watch(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        match self.authority.prepare() {
            Authority::Preparing => return Err(WatchError::Preparing),
            Authority::Authorized(AuthorizedScope::Global) => {}
            _ => return Err(WatchError::Refused),
        }
        if request.wait_seconds > 30 {
            return Err(WatchError::InvalidWait);
        }
        self.repository.execute(request, deadline)
    }
}
