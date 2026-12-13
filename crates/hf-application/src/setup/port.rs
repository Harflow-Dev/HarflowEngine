//! The effects status needs. The adapter owns files, `PATH` search, processes and decoding, so
//! the use case sees only values.
use hf_domain::{setup::value::ConfigValue, workflow::json::Json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvValue {
    Unset,
    Utf8(String),
    /// Set to bytes that are not UTF-8.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRead {
    Missing,
    Text(String),
    /// Another I/O failure, as Python's `str(OSError)`.
    Failed(String),
    /// The file is not UTF-8, as Python's `UnicodeDecodeError` text.
    NotUtf8(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    pub argv: Vec<String>,
    /// `None` inherits the working directory.
    pub cwd: Option<String>,
    pub stdin_null: bool,
    pub timeout_seconds: u64,
}

/// A bounded run. The streams are capped by the adapter; `overflow` says one was cut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOutcome {
    /// Negative for a signal exit, as Python reports it; `None` when it never ran or timed out.
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub overflow: bool,
    /// Why the process could not start, in Python's `could not run ...` wording.
    pub launch_error: Option<String>,
    /// A failure to kill or reap what the run left behind.
    pub cleanup_error: Option<String>,
    /// A read of a pipe failed other than by reaching the end; the text is the I/O error.
    pub capture_error: Option<String>,
    /// A pipe was still open after the child was gone and its group killed (a descendant left the
    /// group), so what was read may be a prefix. Such output must not be parsed.
    pub capture_incomplete: bool,
}

/// How a backup copy ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    Done,
    /// The destination name was taken; nothing was written.
    Exists,
    /// Python's `OSError` text; nothing is left at the destination.
    Failed(String),
}

pub trait SetupPort {
    fn env(&self, name: &str) -> EnvValue;
    /// The raw bytes of a variable that is set, `None` when it is not. Empty is set.
    fn env_bytes(&self, name: &str) -> Option<Vec<u8>>;
    /// `sys.platform`: `darwin`, `linux`, or the Rust operating system name.
    fn platform(&self) -> String;
    fn current_dir(&self) -> Option<String>;
    /// `shutil.which`: the path as joined from a `PATH` entry, not made absolute.
    fn which(&self, name: &str) -> Option<String>;
    fn is_symlink(&self, path: &str) -> bool;
    /// `os.path.realpath`, which resolves what it can and leaves a loop in place. `Err` is a
    /// link target that cannot be read or is not UTF-8, as the text of the failure.
    fn realpath(&self, path: &str) -> Result<String, String>;
    fn read_file(&self, path: &str) -> FileRead;
    fn decode_json(&self, text: &str) -> Result<ConfigValue, String>;
    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String>;
    fn decode_toml(&self, text: &str) -> Result<ConfigValue, String>;
    fn run(&self, request: &RunRequest) -> RunOutcome;
    /// Reads JSON keeping object member order and integers of any size.
    fn decode_json_ordered(&self, text: &str) -> Result<Json, String>;
    /// `json.dumps(value, indent=2)`, without the trailing newline.
    fn render_json(&self, value: &Json) -> String;
    /// The local time as `YYYYmmdd-HHMMSS`, which names a backup.
    fn backup_stamp(&self) -> String;
    /// `Path.exists()`: a missing path is `Ok(false)`; any other failure is Python's text.
    fn path_exists(&self, path: &str) -> Result<bool, String>;
    /// Creates `to` exclusively with the bytes, mode bits and times of `from`.
    fn copy_exclusive(&self, from: &str, to: &str) -> CopyOutcome;
    /// Replaces `path` with `bytes` through a temporary file beside it, creating missing parent
    /// directories. An existing file keeps its mode; a new one is created `0600`. Failure
    /// leaves the original intact and no temporary file behind.
    fn write_atomic(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
}
