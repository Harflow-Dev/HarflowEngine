//! A watch session that outlives its caller gate: one read session, one shared lease.
use super::{POLL, SETUP, WatchSession, unavailable};
use crate::{
    ReadSession, Result, TaskSnapshot, store_failure,
    watch_errors::{is_contention, root_key_error},
};
use hf_application::task_watch::{
    TaskWatchPort, WatchCodecPort, WatchControl, WatchError, cursor_message,
};
use hf_domain::task_watch::{WatchReason, WatchRequest, WatchResult, WatchState};
use std::time::Instant;

/// An open watch session, bound to the store it opened. The gate's snapshots and the watch's
/// polls all read through this one session, so a store that replaces it ends the watch as
/// unavailable; it never watches the replacement.
pub struct OpenWatch<'a, C, T> {
    owner: &'a WatchSession<C, T>,
    session: ReadSession,
    root: String,
}

impl<C: WatchCodecPort, T: WatchControl> WatchSession<C, T> {
    /// Opens the session within `deadline`, the operation deadline, and the two-second setup budget. `None` when the
    /// root does not exist. Contention retries until that budget, then is `StateBusy`.
    pub fn open(
        &self,
        deadline: Instant,
    ) -> std::result::Result<Option<OpenWatch<'_, C, T>>, WatchError> {
        self.control.check()?;
        let setup = deadline.min(self.control.now() + SETUP);
        self.check(setup)?;
        self.open_by(setup)
    }

    /// Retries `open` through contention until the setup deadline, then `StateBusy`. A store
    /// replaced while opening is also `StateBusy`: no cursor has been issued from either store
    /// yet, so a retry is correct. Any other refusal carries the read path's failure.
    pub(crate) fn retry_open(
        &self,
        deadline: Instant,
        mut open: impl FnMut() -> crate::Result<ReadSession>,
    ) -> std::result::Result<ReadSession, WatchError> {
        loop {
            let sampled = self.control.now();
            let opened = open();
            self.control.check()?;
            match opened {
                Ok(session) => {
                    self.check(deadline)?;
                    return Ok(session);
                }
                Err(crate::Error::Replaced) => return Err(WatchError::StateBusy),
                Err(error) if is_contention(&error) => {
                    // The setup deadline, not the generic deadline error, ends contention.
                    if self.control.now() >= deadline {
                        return Err(WatchError::StateBusy);
                    }
                    self.control.wait_until((sampled + POLL).min(deadline))?;
                }
                Err(error) => return Err(WatchError::StateIncompatible(store_failure(&error))),
            }
        }
    }

    pub(super) fn open_by(
        &self,
        setup: Instant,
    ) -> std::result::Result<Option<OpenWatch<'_, C, T>>, WatchError> {
        let Some(session) = self.qualify(setup)? else {
            return Ok(None);
        };
        self.keyed(session, setup).map(Some)
    }

    /// Takes the root token of an opened session.
    pub(crate) fn keyed(
        &self,
        session: ReadSession,
        setup: Instant,
    ) -> std::result::Result<OpenWatch<'_, C, T>, WatchError> {
        let root = session.root_key();
        self.check(setup)?;
        let root = root.map_err(|error| root_key_error(&error))?;
        Ok(OpenWatch {
            owner: self,
            session,
            root,
        })
    }
}

impl<C: WatchCodecPort, T: WatchControl> OpenWatch<'_, C, T> {
    /// Runs `action` in one read transaction of the session. The transaction closes when it
    /// returns; the session and its lease stay open.
    pub fn snapshot<R>(
        &self,
        deadline: Instant,
        action: impl FnOnce(&TaskSnapshot<'_>) -> Result<R>,
    ) -> Result<R> {
        self.session.snapshot(deadline, action)
    }

    /// One invalidation wait on this session, bounded by `deadline`: the operation deadline,
    /// `start + wait-if-cursor + 2 s` from the operation's own start, computed once by the
    /// caller before any setup. It is not recomputed here.
    pub fn watch(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> std::result::Result<WatchResult, WatchError> {
        let owner = self.owner;
        owner.control.check()?;
        if request.wait_seconds > 30 {
            return Err(WatchError::InvalidWait);
        }
        let wait = if request.cursor.is_some() {
            request.wait_seconds
        } else {
            0
        };
        owner.check(deadline)?;
        if let Some(raw) = &request.cursor {
            let previous = owner.codec.decode(raw, &self.root)?;
            if !previous.validate() {
                return Err(WatchError::InvalidCursor(cursor_message::FIELDS));
            }
            if previous.root != self.root {
                return Err(WatchError::InvalidCursor(cursor_message::ROOT));
            }
            owner.check(deadline)?;
            return owner.wait(&self.session, &self.root, previous, wait, deadline);
        }
        match owner.first(&self.session, &self.root, deadline)? {
            Some(cursor) => owner.result(WatchState::Baseline, &cursor, None, deadline),
            None => Ok(unavailable(WatchReason::ObservationUnavailable)),
        }
    }
}

/// The session-preserving watch: the operation deadline is the caller's, as for `watch`.
impl<C: WatchCodecPort, T: WatchControl> TaskWatchPort for OpenWatch<'_, C, T> {
    fn execute(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> std::result::Result<WatchResult, WatchError> {
        self.watch(request, deadline)
    }
}
