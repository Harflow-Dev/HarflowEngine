//! Pure values for `harflow-setup`: the client registry, selection, inspection results and the
//! Python path and quoting rules the setup documents inherit. No I/O happens here.
pub mod cli_client;
mod cli_match;
pub mod cli_result;
pub mod client;
pub mod config_edit;
pub mod inspection;
pub mod outcome;
pub mod path_env;
pub mod pypath;
pub mod pystr;
pub mod shlex;
pub mod state_root;
pub mod value;
pub mod vibe_result;
