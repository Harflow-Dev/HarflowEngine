//! `harflow-setup`: argument parsing, config-file decoders, output rendering and the command flow.
pub mod args;
pub mod cli;
pub mod decode;
pub mod help;
pub mod json_out;
pub mod jsonc;
pub mod render;
pub mod render_action;

mod cli_mutate;
