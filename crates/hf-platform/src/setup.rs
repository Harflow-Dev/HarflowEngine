//! The effects of `harflow-setup --status` on Unix: `PATH` search, config files, symlink
//! resolution and bounded child processes, and the file writes an install makes (backups and
//! atomic replacement), all behind the test-only confinement root.
pub mod confine;
pub mod errors;
pub mod files;
pub mod realpath;
pub mod runner;
pub mod search;
pub mod stamp;
pub mod writes;
