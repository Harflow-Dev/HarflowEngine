//! The effects of `harflow-setup --status` on Unix: `PATH` search, config files, symlink
//! resolution and bounded child processes. Nothing here writes outside a child's own pipes.
pub mod errors;
pub mod files;
pub mod realpath;
pub mod runner;
pub mod search;
