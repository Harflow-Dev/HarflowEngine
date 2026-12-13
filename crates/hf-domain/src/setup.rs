//! Pure values for `harflow-setup`: the client registry, selection, inspection results and the
//! Python path and quoting rules the setup documents inherit. No I/O happens here.
pub mod client;
pub mod inspection;
pub mod path_env;
pub mod pypath;
pub mod pystr;
pub mod shlex;
pub mod state_root;
pub mod value;
