//! Linux process identity and process view over `/proc`.
//!
//! The pure parsing and verdict functions also compile under `cfg(test)` on other Unix
//! hosts so they can be exercised without a Linux machine.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) mod evidence;
mod identity;
pub(crate) mod stat;
mod table;

#[cfg_attr(not(target_os = "linux"), allow(unused_imports))]
pub use identity::{LinuxIdentity, current_parent_identity};
#[cfg_attr(not(target_os = "linux"), allow(unused_imports))]
pub use table::ProcProcessView;

use std::path::Path;

/// The production proc mount. Tests substitute a synthetic root through crate-private seams
/// only; no argument or environment variable reaches them.
pub(crate) const PROC: &str = "/proc";

pub(crate) fn proc_root() -> &'static Path {
    Path::new(PROC)
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(all(test, target_os = "linux"))]
mod tests_real;
#[cfg(test)]
mod tests_table;
