use crate::{
    Limits, ReadSession,
    binding::Binding,
    watch_errors::{PollFailure, is_contention, poll_failure, probe_error},
};
use hf_application::lease::LeasePort;
use hf_application::task_watch::{TaskWatchPort, WatchCodecPort, WatchControl, WatchError};
use hf_domain::task_watch::{WatchCursor, WatchReason, WatchRequest, WatchResult, WatchState};
use std::sync::Arc;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
const POLL: Duration = Duration::from_millis(50);
const SETUP: Duration = Duration::from_secs(2);
pub struct WatchSession<C, T> {
    leases: Arc<dyn LeasePort>,
    root: PathBuf,
    limits: Limits,
    codec: C,
    control: T,
}
impl<C: WatchCodecPort, T: WatchControl> WatchSession<C, T> {
    pub fn new(
        root: impl Into<PathBuf>,
        limits: Limits,
        codec: C,
        control: T,
        leases: Arc<dyn LeasePort>,
    ) -> Self {
        Self {
            leases,
            root: root.into(),
            limits,
            codec,
            control,
        }
    }
    fn check(&self, deadline: Instant) -> Result<(), WatchError> {
        self.control.check()?;
        if self.control.now() >= deadline {
            Err(WatchError::DeadlineExceeded)
        } else {
            Ok(())
        }
    }
    /// Opens the read session, which takes the shared lease and never `io.lock`. Contention
    /// retries at the poll interval until the setup deadline, then is `StateBusy`.
    fn qualify(&self, deadline: Instant) -> Result<Option<ReadSession>, WatchError> {
        let validated = Binding::validate_probe_path(&self.root);
        self.check(deadline)?;
        validated.map_err(probe_error)?;
        let exists = self.root.try_exists();
        self.check(deadline)?;
        let exists = exists.map_err(|_| WatchError::ControlUnavailable)?;
        self.check(deadline)?;
        if !exists {
            return Ok(None);
        }
        loop {
            let sampled = self.control.now();
            let opened = ReadSession::open(&self.root, self.limits, deadline, self.leases.clone());
            self.control.check()?;
            match opened {
                Ok(session) => {
                    self.check(deadline)?;
                    return Ok(Some(session));
                }
                Err(error) if is_contention(&error) => {
                    // The setup deadline, not the generic deadline error, ends contention.
                    if self.control.now() >= deadline {
                        return Err(WatchError::StateBusy);
                    }
                    self.control.wait_until((sampled + POLL).min(deadline))?;
                }
                Err(_) => return Err(WatchError::StateIncompatible),
            }
        }
    }
    fn result(
        &self,
        state: WatchState,
        cursor: &WatchCursor,
        reason: Option<WatchReason>,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        let encoded = self.codec.encode(cursor)?;
        self.check(deadline)?;
        Ok(WatchResult {
            state,
            cursor: Some(encoded),
            reason,
        })
    }
    /// One poll in its own short read, within `min(deadline, now + 50 ms)`. A poll that meets
    /// contention or overruns that budget before the operation deadline is a retry; only the
    /// operation deadline ends the watch as busy.
    fn observe(
        &self,
        session: &ReadSession,
        root: &str,
        deadline: Instant,
    ) -> Result<Observation, WatchError> {
        self.check(deadline)?;
        let admission = deadline.min(self.control.now() + POLL);
        let revision = session.watch_revision(admission);
        self.check(deadline)?;
        match revision {
            Ok(revision) => Ok(Observation::Cursor(WatchCursor {
                root: root.to_owned(),
                epoch: session.identity().generation.clone(),
                revision,
            })),
            Err(error) => match poll_failure(&error) {
                PollFailure::Retry => Ok(Observation::Retry),
                PollFailure::Unavailable => Ok(Observation::Unavailable),
                PollFailure::Incompatible => Err(WatchError::StateIncompatible),
            },
        }
    }
    /// The first successful observation. Retries run to the operation deadline.
    fn first(
        &self,
        session: &ReadSession,
        root: &str,
        deadline: Instant,
    ) -> Result<Option<WatchCursor>, WatchError> {
        loop {
            let sampled = self.control.now();
            match self.observe(session, root, deadline)? {
                Observation::Cursor(cursor) => return Ok(Some(cursor)),
                Observation::Unavailable => return Ok(None),
                Observation::Retry => self.pause(sampled, deadline, deadline)?,
            }
        }
    }
    fn pause(&self, sampled: Instant, until: Instant, deadline: Instant) -> Result<(), WatchError> {
        self.check(deadline)?;
        self.control.wait_until((sampled + POLL).min(until))?;
        self.check(deadline)
    }
    fn wait(
        &self,
        session: &ReadSession,
        root: &str,
        previous: WatchCursor,
        wait: u32,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        let ceiling = deadline.min(self.control.now() + Duration::from_secs(u64::from(wait)));
        loop {
            let sampled = self.control.now();
            let current = match self.observe(session, root, deadline)? {
                Observation::Cursor(current) => current,
                Observation::Unavailable => {
                    return Ok(unavailable(WatchReason::ObservationUnavailable));
                }
                Observation::Retry => {
                    self.pause(sampled, deadline, deadline)?;
                    continue;
                }
            };
            if current.epoch != previous.epoch {
                return self.result(
                    WatchState::Reset,
                    &current,
                    Some(WatchReason::EpochChanged),
                    deadline,
                );
            }
            if current.revision < previous.revision {
                return self.result(
                    WatchState::Reset,
                    &current,
                    Some(WatchReason::Discontinuity),
                    deadline,
                );
            }
            if current.revision > previous.revision {
                return self.result(WatchState::Changed, &current, None, deadline);
            }
            self.check(deadline)?;
            // A timeout rests on a successful poll that started at or after the ceiling.
            if sampled >= ceiling {
                return self.result(WatchState::Timeout, &current, None, deadline);
            }
            self.control.wait_until((sampled + POLL).min(ceiling))?;
            self.check(deadline)?;
        }
    }
}
enum Observation {
    Cursor(WatchCursor),
    Retry,
    Unavailable,
}
impl<C: WatchCodecPort, T: WatchControl> TaskWatchPort for WatchSession<C, T> {
    fn execute(
        &self,
        request: &WatchRequest,
        caller_deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        self.control.check()?;
        if request.wait_seconds > 30 {
            return Err(WatchError::InvalidWait);
        }
        let start = self.control.now();
        let wait = if request.cursor.is_some() {
            request.wait_seconds
        } else {
            0
        };
        let deadline = caller_deadline.min(start + Duration::from_secs(u64::from(wait) + 2));
        self.check(deadline)?;
        let qualified = match self.qualify(deadline.min(start + SETUP)) {
            Err(WatchError::ControlUnavailable) => {
                return Ok(unavailable(WatchReason::ObservationUnavailable));
            }
            other => other?,
        };
        let Some(session) = qualified else {
            return Ok(unavailable(WatchReason::StateMissing));
        };
        let root = session.root_key();
        self.check(deadline)?;
        let root = match root {
            Ok(root) => root,
            Err(_) => return Ok(unavailable(WatchReason::ObservationUnavailable)),
        };
        if let Some(raw) = &request.cursor {
            let previous = self.codec.decode(raw, &root)?;
            if !previous.validate() || previous.root != root {
                return Err(WatchError::InvalidCursor);
            }
            self.check(deadline)?;
            return self.wait(&session, &root, previous, wait, deadline);
        }
        match self.first(&session, &root, deadline)? {
            Some(cursor) => self.result(WatchState::Baseline, &cursor, None, deadline),
            None => Ok(unavailable(WatchReason::ObservationUnavailable)),
        }
    }
}
fn unavailable(reason: WatchReason) -> WatchResult {
    WatchResult {
        state: WatchState::Unavailable,
        cursor: None,
        reason: Some(reason),
    }
}
