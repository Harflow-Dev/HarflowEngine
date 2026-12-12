//! Production composition seams. Public command admission remains separate.
pub mod statistics_index;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod statistics_stream;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod task_runtime;
#[cfg(test)]
mod test_lock;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod workflow_catalog;
