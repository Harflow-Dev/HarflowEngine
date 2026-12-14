//! Fault and observation points that exist only in unit-test builds.
//!
//! Every hook is a thread-local, scoped install: the closure is cloned out of its cell
//! before it is called, so no cell is borrowed while it runs. A hook that is not
//! installed leaves the production behaviour unchanged.
use super::{
    Error, OwnerEntry, WriterEntry, owner_runtime::Runtime as OwnerRuntime, stream::Stream,
    writer_service::Runtime as WriterRuntime, writer_slot::WriterSlot,
};
use hf_domain::{
    ownership::OwnerClaim, prepared_launch::BinaryPin, task_lifecycle::LifecycleBinding,
};
use hf_platform::{process::ReaderPolicy, task_runtime::caller::CallerObservation};
use hf_storage::{WalMaintenance, WriterOptions};
use std::{
    cell::RefCell,
    io,
    rc::Rc,
    thread::LocalKey,
    time::{Duration, Instant},
};

/// Dispatcher-side point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DispatchPoint {
    BeforeIntentRootCheck,
    AfterT0,
}
/// Open-stage points of the dispatcher's classify-acquire loop; no launch binding exists yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OpenPoint {
    /// Before each lease-free classification of the loop.
    BeforeClassify,
    /// Under both exclusive leases of an in-place initialization, before its recheck.
    UnderInitLease,
    /// After a marked store was opened, before its dataset row is looked for.
    AfterMarkedOpen,
}
/// Owner-side points of the start phase.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum OwnerPoint {
    AfterT1,
    AfterT2,
    BeforeStarted,
    BeforeCancelPoll,
    /// After idle confirmation, before the final cancellation and capture checks.
    BeforeIdleCloseCheck,
    AfterCancelAdopted,
    AfterCancelSignal,
    /// Before each real discovery, after the live-child gate.
    BeforeDiscover,
    /// After the final marker was acknowledged, before the terminal publication.
    AfterFinalScan,
}
/// Poll boundaries on opposite sides of the writer's permanent poison guard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WriterPollStage {
    BeforeRead,
    BeforeAdopt,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ControlWriteStage {
    BeforeOpen,
    BeforeRequest,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WriterPoint {
    BeforeParentCheck,
    BeforeAckSend,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WriterTeardownStage {
    BeforeClose,
    DescriptorsClosed,
    HoldDropped,
}
/// How the retained-cause write is made to fail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CauseFault {
    /// The write fails before any file exists.
    Io,
    /// The single write transfers at most this many bytes.
    ShortWrite(usize),
}
type Cell<H> = RefCell<Option<Rc<H>>>;
pub(super) type DispatchHook = dyn Fn(DispatchPoint, &LifecycleBinding) -> Result<(), Error>;
pub(super) type OpenHook = dyn Fn(OpenPoint);
pub(super) type QuietElapsedHook = dyn Fn(Duration) -> Duration;
pub(super) type BudgetHook = dyn Fn() -> Option<Duration>;
pub(super) type OwnerHook = dyn Fn(OwnerPoint, &mut OwnerRuntime) -> Result<(), Error>;
pub(super) type WriterPollHook = dyn Fn(WriterPollStage, bool) -> Result<(), Error>;
pub(super) type ControlWriteHook =
    dyn Fn(ControlWriteStage, &hf_domain::task_read::TaskId, Instant) -> hf_storage::Result<()>;
pub(super) type CallerHook = dyn Fn(u32, Instant) -> io::Result<CallerObservation>;
pub(super) type OwnerRetainedHook = dyn Fn(&mut OwnerRuntime);
pub(super) type WriterRetainedHook = dyn Fn(&mut WriterRuntime);
pub(super) type WriterHook = dyn Fn(WriterPoint, &mut WriterRuntime) -> Result<(), Error>;
pub(super) type WriterTeardownHook = dyn Fn(WriterTeardownStage, &std::path::Path);
pub(super) type EntryRetainedHook = dyn Fn(&mut WriterEntry);
pub(super) type StreamHook = dyn Fn(&mut Stream);
pub(super) type CauseHook = dyn Fn() -> Option<CauseFault>;
pub(super) type StallHook = dyn Fn() -> Option<Duration>;
pub(super) type DelayHook = dyn Fn() -> Option<Duration>;
pub(super) type DiagHook = dyn Fn(&[u8]);
pub(super) type OptionsHook = dyn Fn(WriterOptions) -> WriterOptions;
pub(super) type IdleHook = dyn Fn() -> Option<hf_storage::Result<WalMaintenance>>;
pub(super) type PinHook = dyn Fn(Pin) -> Pin;
pub(super) type SlotHook = dyn Fn(&OwnerEntry, &OwnerClaim) -> Result<WriterSlot, Error>;
pub(super) type OwnerAckHook =
    dyn Fn(
        hf_domain::task_runtime::WriterAcknowledgement,
    ) -> Result<hf_domain::task_runtime::WriterAcknowledgement, Error>;
pub(super) type CancelSignalHook =
    dyn Fn(
        &hf_domain::process::ProcessIdentity,
        hf_platform::process::OwnedSignal,
    ) -> Option<io::Result<hf_platform::process::SignalOutcome>>;
pub(super) type DiscoveryHook = dyn Fn() -> Option<hf_platform::process::Discovery>;
pub(super) type Pin = Result<BinaryPin, hf_domain::task_launch::LaunchRefusal>;
thread_local! {
    static DISPATCH: Cell<DispatchHook> = const { RefCell::new(None) };
    static OPEN: Cell<OpenHook> = const { RefCell::new(None) };
    static QUIET_ELAPSED: Cell<QuietElapsedHook> = const { RefCell::new(None) };
    static BUDGET: Cell<BudgetHook> = const { RefCell::new(None) };
    static LAUNCH_BUDGET: Cell<BudgetHook> = const { RefCell::new(None) };
    static OWNER: Cell<OwnerHook> = const { RefCell::new(None) };
    static CALLER: Cell<CallerHook> = const { RefCell::new(None) };
    static OWNER_RETAINED: Cell<OwnerRetainedHook> = const { RefCell::new(None) };
    static WRITER_RETAINED: Cell<WriterRetainedHook> = const { RefCell::new(None) };
    static ENTRY_RETAINED: Cell<EntryRetainedHook> = const { RefCell::new(None) };
    static STREAM: Cell<StreamHook> = const { RefCell::new(None) };
    static CAUSE: Cell<CauseHook> = const { RefCell::new(None) };
    static STALL: Cell<StallHook> = const { RefCell::new(None) };
    static DELAY: Cell<DelayHook> = const { RefCell::new(None) };
    static RAW_DELAY: Cell<DelayHook> = const { RefCell::new(None) };
    static DIAG: Cell<DiagHook> = const { RefCell::new(None) };
    static OPTIONS: Cell<OptionsHook> = const { RefCell::new(None) };
    static IDLE: Cell<IdleHook> = const { RefCell::new(None) };
    static PIN: Cell<PinHook> = const { RefCell::new(None) };
    static SLOT: Cell<SlotHook> = const { RefCell::new(None) };
    static OWNER_ACK: Cell<OwnerAckHook> = const { RefCell::new(None) };
    static CANCEL_SIGNAL: Cell<CancelSignalHook> = const { RefCell::new(None) };
    static DISCOVERY: Cell<DiscoveryHook> = const { RefCell::new(None) };
    static SURVIVOR_SCAN_CLOCK: Cell<Instant> = const { RefCell::new(None) };
    static WRITER_POLL: Cell<WriterPollHook> = const { RefCell::new(None) };
    static CONTROL_WRITE: Cell<ControlWriteHook> = const { RefCell::new(None) };
    static SELECTIVE_STOP_TARGET: Cell<(String, String)> = const { RefCell::new(None) };
    static WRITER: Cell<WriterHook> = const { RefCell::new(None) };
    static WRITER_TEARDOWN: Cell<WriterTeardownHook> = const { RefCell::new(None) };
}
/// An installed hook; dropping it restores what the cell held before.
pub(super) struct Installed<H: ?Sized + 'static> {
    key: &'static LocalKey<Cell<H>>,
    previous: Option<Rc<H>>,
}
impl<H: ?Sized + 'static> Drop for Installed<H> {
    fn drop(&mut self) {
        let previous = self.previous.take();
        self.key.with(|cell| *cell.borrow_mut() = previous);
    }
}
fn install<H: ?Sized + 'static>(key: &'static LocalKey<Cell<H>>, hook: Rc<H>) -> Installed<H> {
    let previous = key.with(|cell| cell.borrow_mut().replace(hook));
    Installed { key, previous }
}
fn current<H: ?Sized + 'static>(key: &'static LocalKey<Cell<H>>) -> Option<Rc<H>> {
    key.with(|cell| cell.borrow().clone())
}
macro_rules! installer {
    ($name:ident, $key:ident, $hook:ty) => {
        #[allow(dead_code)]
        pub(super) fn $name(hook: Rc<$hook>) -> Installed<$hook> {
            install(&$key, hook)
        }
    };
}
installer!(install_dispatch, DISPATCH, DispatchHook);
installer!(install_open, OPEN, OpenHook);
installer!(install_budget, BUDGET, BudgetHook);
installer!(install_launch_budget, LAUNCH_BUDGET, BudgetHook);
installer!(install_quiet_elapsed, QUIET_ELAPSED, QuietElapsedHook);
installer!(install_owner, OWNER, OwnerHook);
installer!(install_caller, CALLER, CallerHook);
installer!(install_owner_retained, OWNER_RETAINED, OwnerRetainedHook);
installer!(install_writer_retained, WRITER_RETAINED, WriterRetainedHook);
installer!(install_entry_retained, ENTRY_RETAINED, EntryRetainedHook);
installer!(install_stream, STREAM, StreamHook);
installer!(install_cause, CAUSE, CauseHook);
installer!(install_stall, STALL, StallHook);
installer!(install_delay, DELAY, DelayHook);
installer!(install_raw_delay, RAW_DELAY, DelayHook);
installer!(install_diag, DIAG, DiagHook);
installer!(install_options, OPTIONS, OptionsHook);
installer!(install_idle, IDLE, IdleHook);
installer!(install_pin, PIN, PinHook);
installer!(install_slot, SLOT, SlotHook);
installer!(install_owner_ack, OWNER_ACK, OwnerAckHook);
installer!(install_cancel_signal, CANCEL_SIGNAL, CancelSignalHook);
installer!(install_discovery, DISCOVERY, DiscoveryHook);
#[allow(dead_code)]
pub(super) fn install_survivor_scan_clock(now: Instant) -> Installed<Instant> {
    install(&SURVIVOR_SCAN_CLOCK, Rc::new(now))
}
#[inline(never)]
pub(super) fn survivor_scan_now() -> Option<Instant> {
    current(&SURVIVOR_SCAN_CLOCK).map(|now| *now)
}
installer!(install_writer_poll, WRITER_POLL, WriterPollHook);
installer!(install_control_write, CONTROL_WRITE, ControlWriteHook);
installer!(install_writer, WRITER, WriterHook);
installer!(install_writer_teardown, WRITER_TEARDOWN, WriterTeardownHook);

/// Selects one exact stop target for a fixture owner run. The value is consumed once,
/// so it cannot accidentally select a later task or owner in the same test scope.
#[allow(dead_code)]
pub(super) fn install_selective_stop_target(
    task_id: String,
    request_id: String,
) -> Installed<(String, String)> {
    install(&SELECTIVE_STOP_TARGET, Rc::new((task_id, request_id)))
}

#[inline(never)]
pub(super) fn selective_stop_target() -> Option<(String, String)> {
    SELECTIVE_STOP_TARGET.with(|cell| cell.borrow_mut().take().map(|value| (*value).clone()))
}

#[inline(never)]
pub(super) fn writer_hit(point: WriterPoint, runtime: &mut WriterRuntime) -> Result<(), Error> {
    current(&WRITER).map_or(Ok(()), |hook| hook(point, runtime))
}
#[inline(never)]
pub(super) fn writer_teardown(stage: WriterTeardownStage, root: &std::path::Path) {
    if let Some(hook) = current(&WRITER_TEARDOWN) {
        hook(stage, root);
    }
}

#[inline(never)]
pub(super) fn control_write(
    stage: ControlWriteStage,
    task: &hf_domain::task_read::TaskId,
    deadline: Instant,
) -> hf_storage::Result<()> {
    current(&CONTROL_WRITE).map_or(Ok(()), |hook| hook(stage, task, deadline))
}

#[inline(never)]
pub(super) fn writer_poll(stage: WriterPollStage, poisoned: bool) -> Result<(), Error> {
    current(&WRITER_POLL).map_or(Ok(()), |hook| hook(stage, poisoned))
}

#[inline(never)]
pub(super) fn owner_ack(
    ack: hf_domain::task_runtime::WriterAcknowledgement,
) -> Result<hf_domain::task_runtime::WriterAcknowledgement, Error> {
    match current(&OWNER_ACK) {
        Some(hook) => hook(ack),
        None => Ok(ack),
    }
}
#[inline(never)]
pub(super) fn cancel_signal(
    child: &hf_domain::process::ProcessIdentity,
    signal: hf_platform::process::OwnedSignal,
) -> Option<io::Result<hf_platform::process::SignalOutcome>> {
    current(&CANCEL_SIGNAL).and_then(|hook| hook(child, signal))
}

/// A scripted discovery replacing the real one, when one is installed.
#[inline(never)]
pub(super) fn survivor_discovery() -> Option<hf_platform::process::Discovery> {
    current(&DISCOVERY).and_then(|hook| hook())
}

#[inline(never)]
pub(super) fn dispatch_hit(point: DispatchPoint, binding: &LifecycleBinding) -> Result<(), Error> {
    current(&DISPATCH).map_or(Ok(()), |hook| hook(point, binding))
}
#[inline(never)]
pub(super) fn open_hit(point: OpenPoint) {
    if let Some(hook) = current(&OPEN) {
        hook(point);
    }
}
/// The command deadline of one run: an installed budget, otherwise `default`.
#[inline(never)]
pub(super) fn run_budget(default: Duration) -> Duration {
    current(&BUDGET).and_then(|hook| hook()).unwrap_or(default)
}
/// The post-T0 launch wait of one run: an installed budget, otherwise `default`.
#[inline(never)]
pub(super) fn launch_budget(default: Duration) -> Duration {
    current(&LAUNCH_BUDGET)
        .and_then(|hook| hook())
        .unwrap_or(default)
}
#[inline(never)]
pub(super) fn owner_hit(point: OwnerPoint, runtime: &mut OwnerRuntime) -> Result<(), Error> {
    current(&OWNER).map_or(Ok(()), |hook| hook(point, runtime))
}
/// The scripted observation when one is installed, otherwise the real one.
#[inline(never)]
pub(super) fn observe_caller(pid: u32, deadline: Instant) -> io::Result<CallerObservation> {
    match current(&CALLER) {
        Some(hook) => hook(pid, deadline),
        None => hf_platform::task_runtime::caller::observe_caller(pid, deadline),
    }
}
#[inline(never)]
pub(super) fn owner_retained(runtime: &mut OwnerRuntime) {
    if let Some(hook) = current(&OWNER_RETAINED) {
        hook(runtime);
    }
}
#[inline(never)]
pub(super) fn writer_retained(runtime: &mut WriterRuntime) {
    if let Some(hook) = current(&WRITER_RETAINED) {
        hook(runtime);
    }
}
#[inline(never)]
pub(super) fn entry_retained(entry: &mut WriterEntry) {
    if let Some(hook) = current(&ENTRY_RETAINED) {
        hook(entry);
    }
}
#[inline(never)]
pub(super) fn writer_options(base: WriterOptions) -> WriterOptions {
    match current(&OPTIONS) {
        Some(hook) => hook(base),
        None => base,
    }
}
/// An override of the idle maintenance outcome, consulted inside the maintenance closure.
#[inline(never)]
pub(super) fn idle_outcome() -> Option<hf_storage::Result<WalMaintenance>> {
    current(&IDLE).and_then(|hook| hook())
}
#[inline(never)]
pub(super) fn backend_pin(observed: Pin) -> Pin {
    match current(&PIN) {
        Some(hook) => hook(observed),
        None => observed,
    }
}
#[inline(never)]
pub(super) fn writer_slot(
    entry: &OwnerEntry,
    claim: &OwnerClaim,
) -> Option<Result<WriterSlot, Error>> {
    current(&SLOT).map(|hook| hook(entry, claim))
}
/// Called with the stream before and after every consumed batch.
#[inline(never)]
pub(super) fn stream_hook(stream: &mut Stream) {
    if let Some(hook) = current(&STREAM) {
        hook(stream);
    }
}

/// A forced failure of the retained-cause write, when one is installed.
#[inline(never)]
pub(super) fn cause_write_fault() -> Option<CauseFault> {
    current(&CAUSE).and_then(|hook| hook())
}
/// The reader policy of an owner: the production one unless a stall bound is installed.
#[inline(never)]
pub(super) fn reader_policy(base: ReaderPolicy) -> ReaderPolicy {
    current(&STALL)
        .and_then(|hook| hook())
        .map_or(base, ReaderPolicy::with_stall)
}
/// A pause before each command the writer answers, when one is installed.
#[inline(never)]
pub(super) fn exchange_delay() -> Option<Duration> {
    current(&DELAY).and_then(|hook| hook())
}
/// A pause before the writer's raw capture preparation, when one is installed.
#[inline(never)]
pub(super) fn raw_prepare_delay() -> Option<Duration> {
    current(&RAW_DELAY).and_then(|hook| hook())
}
/// Takes a diagnostic line when a sink is installed; true when it was taken.
#[inline(never)]
pub(super) fn diag_hit(line: &[u8]) -> bool {
    current(&DIAG).is_some_and(|hook| {
        hook(line);
        true
    })
}

/// Advances only the elapsed quiet observation in an explicitly installed test scope.
pub(super) fn quiet_elapsed(actual: Duration) -> Duration {
    current(&QUIET_ELAPSED).map_or(actual, |hook| hook(actual))
}
