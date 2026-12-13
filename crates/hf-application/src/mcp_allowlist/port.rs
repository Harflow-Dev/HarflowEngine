//! The effects a read needs. The adapter owns the environment, files, `PATH` search, the bounded
//! process and the decoders, so the use case sees only values.
use crate::setup::port::{EnvValue, FileRead, RunOutcome, RunRequest};
use hf_domain::setup::value::ConfigValue;

pub trait AllowlistPort {
    fn env(&self, name: &str) -> EnvValue;
    /// The raw bytes of a variable that is set (empty counts), for the worker-marker decision.
    fn env_bytes(&self, name: &str) -> Option<Vec<u8>>;
    /// `Path.exists()`: follows symlinks; an error is Python's `OSError` text.
    fn exists(&self, path: &str) -> Result<bool, String>;
    fn read_file(&self, path: &str) -> FileRead;
    /// `shutil.which`.
    fn which(&self, name: &str) -> Option<String>;
    fn run(&self, request: &RunRequest) -> RunOutcome;
    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String>;
    fn decode_toml(&self, text: &str) -> Result<ConfigValue, String>;
}
