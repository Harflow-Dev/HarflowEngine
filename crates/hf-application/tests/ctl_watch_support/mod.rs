#![allow(dead_code)]
//! A scripted watch opener over the shared task-read world: what `open` answers, what the watch
//! answers, and a log of the roots, sessions and deadlines the gate and the watch each used.
use crate::task_reads_support::{World, caller, identity, root};
use hf_application::ctl::task_reads::{Reads, task_list_watch};
use hf_application::{
    ctl::task_reads::{ReadError, TaskSnapshotPort, WatchOpenPort, WatchSessionPort},
    task_watch::{TaskWatchPort, WatchError},
};
use hf_domain::ctl::caller::{EnvMarkers, PidObservation};
use hf_domain::{
    ctl::state_root::StateRoot,
    task_watch::{WatchReason, WatchRequest, WatchResult, WatchState},
};
use std::time::Duration;
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};

pub type Reply = Result<WatchResult, WatchError>;

/// A scripted opener over the shared world: what `open` answers, what the watch answers, and
/// a log of the session the gate and the watch each used.
pub struct Sessions<'w> {
    pub world: &'w World,
    pub open: RefCell<Option<Result<bool, WatchError>>>,
    pub reply: RefCell<Option<Reply>>,
    pub snapshot_failure: RefCell<Option<ReadError>>,
    pub opens: Cell<usize>,
    pub live_snapshots: Cell<usize>,
    /// `(session, live snapshots)` of each watch call, and the request and deadline it got.
    pub watches: RefCell<Vec<(usize, usize, WatchRequest, Instant)>>,
    pub snapshots: RefCell<Vec<usize>>,
    /// The root and deadline each `open` got, and the deadline of each gate snapshot.
    pub opened: RefCell<Vec<(StateRoot, Instant)>>,
    pub snapshot_deadlines: RefCell<Vec<Instant>>,
}

pub struct Session<'a, 'w> {
    pub owner: &'a Sessions<'w>,
    pub id: usize,
}

impl<'w> Sessions<'w> {
    pub fn new(world: &'w World) -> Self {
        Self {
            world,
            open: RefCell::new(None),
            reply: RefCell::new(Some(Ok(baseline()))),
            snapshot_failure: RefCell::new(None),
            opens: Cell::new(0),
            live_snapshots: Cell::new(0),
            watches: RefCell::new(Vec::new()),
            snapshots: RefCell::new(Vec::new()),
            opened: RefCell::new(Vec::new()),
            snapshot_deadlines: RefCell::new(Vec::new()),
        }
    }
}

impl WatchOpenPort for Sessions<'_> {
    fn open(
        &self,
        root: &StateRoot,
        deadline: Instant,
    ) -> Result<Option<Box<dyn WatchSessionPort + '_>>, WatchError> {
        self.world.note("open".into());
        self.opened.borrow_mut().push((root.clone(), deadline));
        self.opens.set(self.opens.get() + 1);
        match self.open.borrow_mut().take() {
            Some(Err(error)) => Err(error),
            Some(Ok(false)) => Ok(None),
            _ => Ok(Some(Box::new(Session {
                owner: self,
                id: self.opens.get(),
            }))),
        }
    }
}

impl WatchSessionPort for Session<'_, '_> {
    fn with_snapshot(
        &self,
        deadline: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError> {
        let owner = self.owner;
        owner.world.note("snapshot".into());
        owner.snapshots.borrow_mut().push(self.id);
        owner.snapshot_deadlines.borrow_mut().push(deadline);
        if let Some(error) = owner.snapshot_failure.borrow_mut().take() {
            return Err(error);
        }
        owner.live_snapshots.set(owner.live_snapshots.get() + 1);
        let outcome = action(owner.world);
        owner.live_snapshots.set(owner.live_snapshots.get() - 1);
        outcome
    }
}

impl TaskWatchPort for Session<'_, '_> {
    fn execute(&self, request: &WatchRequest, deadline: Instant) -> Reply {
        let owner = self.owner;
        owner.world.note("watch".into());
        owner.watches.borrow_mut().push((
            self.id,
            owner.live_snapshots.get(),
            request.clone(),
            deadline,
        ));
        owner.reply.borrow_mut().take().expect("one watch")
    }
}

pub fn baseline() -> WatchResult {
    WatchResult {
        state: WatchState::Baseline,
        cursor: Some("cursor".into()),
        reason: None,
    }
}

pub fn unavailable(reason: WatchReason) -> WatchResult {
    WatchResult {
        state: WatchState::Unavailable,
        cursor: None,
        reason: Some(reason),
    }
}

pub fn wait(cursor: Option<&str>) -> WatchRequest {
    WatchRequest {
        cursor: cursor.map(str::to_owned),
        wait_seconds: 7,
    }
}

pub fn run(
    world: &World,
    sessions: &Sessions<'_>,
    markers: EnvMarkers,
    request: &WatchRequest,
) -> Result<WatchResult, ReadError> {
    let reads: Reads<'_> = world.reads(markers);
    task_list_watch(
        &reads,
        &root(),
        request,
        Instant::now() + Duration::from_secs(9),
        sessions,
    )
}

pub fn agent(world: &mut World) {
    world.callers = vec![caller(9, 400)];
    world
        .seen
        .insert(400, PidObservation::Present(identity(400)));
}
