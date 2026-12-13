//! Process-wide retained sentinel descriptors. No descriptor eviction is permitted.
use hf_application::lease::{LeaseError, LeaseGuard, LeaseMode, LeasePort};
use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Instant,
};
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
mod darwin;
pub fn shared() -> Arc<dyn LeasePort> {
    static INSTANCE: OnceLock<Arc<Adapter>> = OnceLock::new();
    INSTANCE.get_or_init(|| Arc::new(Adapter)).clone()
}
struct Adapter;
impl LeasePort for Adapter {
    fn acquire(
        &self,
        path: &Path,
        mode: LeaseMode,
        create: bool,
        deadline: Instant,
    ) -> Result<Box<dyn LeaseGuard>, LeaseError> {
        #[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
        {
            darwin::acquire(path, mode, create, deadline)
        }
        #[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
        {
            let _ = (path, mode, create, deadline);
            Err(LeaseError::Unavailable)
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use darwin::{ExecLeaseBarrier, check_exec_image, exec_barrier, restore_blocking_stdio};
