//! The store-backed read composition of `harflow-ctl`, one arm per platform: the same ports
//! on macOS arm64 and Linux, differing only in the process view; no reads elsewhere.
use hf_application::ctl::task_reads::{Reads, WatchOpenPort};
use hf_domain::{ctl::state_root::StateRoot, process::ProcessIdentity};

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
use super::store_reads::{FsRoots, SnapshotStore};
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
use hf_domain::ctl::caller::EnvMarkers;

/// The deadline of one read command.
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
const READ_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// The process view of this platform: `ps` on macOS, `/proc` on Linux.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
static SYSTEM_VIEW: hf_platform::process::PsProcessView =
    hf_platform::process::PsProcessView::system();
#[cfg(target_os = "linux")]
static SYSTEM_VIEW: hf_platform::process::ProcProcessView =
    hf_platform::process::ProcProcessView::system();

/// The ports of the store-backed reads, with the deadline and markers of this invocation.
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub(super) fn reads() -> Option<Reads<'static>> {
    Some(Reads {
        roots: &FsRoots,
        store: &SnapshotStore,
        process: &SYSTEM_VIEW,
        markers: EnvMarkers::observe(&|key| std::env::var_os(key).map(|value| !value.is_empty())),
        deadline: std::time::Instant::now() + READ_BUDGET,
    })
}
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn reads() -> Option<Reads<'static>> {
    None
}

/// The root-bound session opener for the task-list wait.
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub(super) fn task_watch(root: &StateRoot) -> Option<Box<dyn WatchOpenPort>> {
    Some(Box::new(super::store_watch::StoreWatch::new(root)))
}
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn task_watch(root: &StateRoot) -> Option<Box<dyn WatchOpenPort>> {
    let _ = root;
    None
}

/// The direct parent with start and boot evidence, for `--observer-parent`.
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub(super) fn observer_parent() -> Option<ProcessIdentity> {
    hf_platform::process::current_parent_identity()
}
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn observer_parent() -> Option<ProcessIdentity> {
    None
}
