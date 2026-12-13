//! The production setup port: platform effects composed with the interface decoders.
use hf_application::setup::port::{
    CopyOutcome, EnvValue, FileRead, RunOutcome, RunRequest, SetupPort,
};
use hf_domain::{setup::value::ConfigValue, workflow::json::Json};
use hf_interfaces::{
    setup::{decode, jsonc},
    workflow::{
        json_render::{Style, render},
        json_text::{Limits, ParseError, parse_with},
    },
};
use hf_platform::setup::{files, realpath, runner, search, stamp, writes};
use std::os::unix::ffi::OsStrExt;

/// Existing configs are read without a size bound of their own; nesting follows `serde_json`.
const ORDERED_LIMITS: Limits = Limits {
    max_bytes: usize::MAX,
    max_depth: 128,
};

#[derive(Default)]
pub struct HostSetup {
    limits: runner::Limits,
}

impl SetupPort for HostSetup {
    fn env(&self, name: &str) -> EnvValue {
        match std::env::var_os(name) {
            None => EnvValue::Unset,
            Some(value) => value.into_string().map_or(EnvValue::Other, EnvValue::Utf8),
        }
    }

    fn env_bytes(&self, name: &str) -> Option<Vec<u8>> {
        std::env::var_os(name).map(|value| value.as_bytes().to_vec())
    }

    fn platform(&self) -> String {
        match std::env::consts::OS {
            "macos" => "darwin".to_owned(),
            other => other.to_owned(),
        }
    }

    fn current_dir(&self) -> Option<String> {
        std::env::current_dir()
            .ok()
            .and_then(|dir| dir.into_os_string().into_string().ok())
    }

    fn which(&self, name: &str) -> Option<String> {
        search::which_env(name)
    }

    fn is_symlink(&self, path: &str) -> bool {
        files::is_symlink(path)
    }

    fn realpath(&self, path: &str) -> Result<String, String> {
        realpath::realpath(path)
    }

    fn read_file(&self, path: &str) -> FileRead {
        files::read_file(path)
    }

    fn decode_json(&self, text: &str) -> Result<ConfigValue, String> {
        decode::json(text)
    }

    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String> {
        jsonc::loads(text)
    }

    fn decode_toml(&self, text: &str) -> Result<ConfigValue, String> {
        decode::toml(text)
    }

    fn run(&self, request: &RunRequest) -> RunOutcome {
        runner::run(request, self.limits)
    }

    fn decode_json_ordered(&self, text: &str) -> Result<Json, String> {
        // Unreachable in practice: the text was accepted by the stricter `decode_json` first, so the
        // ordered reader (same limits, a superset of its grammar) only fails on a bug. The text
        // still says what failed.
        parse_with(text, ORDERED_LIMITS).map_err(|error| match error {
            ParseError::Syntax(at) => format!("invalid JSON at byte {at}"),
            ParseError::TooLarge => "the document is too large".to_owned(),
            ParseError::TooDeep => "the document nests too deeply".to_owned(),
            ParseError::IntegerTooLong => "an integer has too many digits".to_owned(),
            ParseError::LoneSurrogate => "a lone surrogate escape".to_owned(),
        })
    }

    fn render_json(&self, value: &Json) -> String {
        render(value, Style::Pretty)
    }

    fn backup_stamp(&self) -> String {
        stamp::backup_stamp()
    }

    fn path_exists(&self, path: &str) -> Result<bool, String> {
        files::path_exists(path)
    }

    fn copy_exclusive(&self, from: &str, to: &str) -> CopyOutcome {
        writes::copy_exclusive(from, to)
    }

    fn write_atomic(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        writes::write_atomic(path, bytes)
    }
}
