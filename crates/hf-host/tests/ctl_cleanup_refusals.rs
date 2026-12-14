#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Cleanup commands parse their selectors and refuse before resolving any target.
#[path = "ctl_cleanup_refusals/cleanup_refusal_authority.rs"]
mod cleanup_refusal_authority;
#[path = "ctl_cleanup_refusals/cleanup_refusal_syntax.rs"]
mod cleanup_refusal_syntax;
mod ctl_reads_store_support;
mod ctl_workflow_support;
#[path = "ctl_cleanup_refusals/support.rs"]
mod support;
