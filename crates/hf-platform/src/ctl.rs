//! Filesystem and environment adapters for the public ctl surface.
#[cfg(target_os = "macos")]
mod artifact_authority;
#[cfg(target_os = "macos")]
pub mod artifact_register;
#[cfg(target_os = "macos")]
pub mod artifact_target;
#[cfg(target_os = "macos")]
pub mod bounded_output;
pub mod inventory;
#[cfg(target_os = "macos")]
mod kernel_spelling;
pub mod operation_id;
pub mod path_resolver;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod recovery_fs;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod stat_conv;
pub mod state_observer;
pub mod state_root;
pub mod system_clock;
pub mod workflow_ids;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod archive_fs;
