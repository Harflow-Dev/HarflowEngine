//! Production composition seams. Public command admission remains separate.
pub mod statistics_index;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod statistics_stream;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod task_runtime;
#[cfg(test)]
mod test_lock;
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub mod workflow_catalog;

/// Pure host selection; Linux launch remains gated independently.
pub mod prompt_policy;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub mod workflow_runs;
