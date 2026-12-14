#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Individually reviewed native boundaries: the macOS sysctl call and the
//! GNU/Linux retained spawn call. Every other crate forbids this lint category;
//! this crate denies it, with an expectation only at each pinned statement.

#[cfg(target_os = "macos")]
mod read_into;
#[cfg(target_os = "macos")]
pub use read_into::read_into;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux_spawn;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub use linux_spawn::{SpawnDescriptors, spawn};
