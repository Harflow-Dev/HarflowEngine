#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Internal bounded owned-child primitives. No public runtime capability is implied.
pub mod process;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod fixture;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod recovery;

pub mod lease;

pub mod durability;

pub mod qualification;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod prepared_launch;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod st04_fixture;

pub mod ctl;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod backend_launch;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod task_runtime;

#[cfg(unix)]
pub mod setup;

#[cfg(unix)]
pub mod codex_settings;
