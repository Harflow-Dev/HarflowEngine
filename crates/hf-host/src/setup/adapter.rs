//! The production setup port: platform effects composed with the interface decoders.
use hf_application::setup::port::{EnvValue, FileRead, RunOutcome, RunRequest, SetupPort};
use hf_domain::setup::value::ConfigValue;
use hf_interfaces::setup::{decode, jsonc};
use hf_platform::setup::{files, realpath, runner, search};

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

    /// Entries that are not UTF-8 cannot be shown or compared as text, so they are dropped one by
    /// one; an empty entry that remains still means the working directory, and a `PATH` that was
    /// empty to begin with finds nothing.
    fn which(&self, name: &str) -> Option<String> {
        let Some(value) = std::env::var_os("PATH") else {
            return search::which(name, None);
        };
        if value.is_empty() {
            return None;
        }
        let entries: Vec<String> = std::env::split_paths(&value)
            .filter_map(|entry| entry.into_os_string().into_string().ok())
            .collect();
        search::which_entries(name, &entries, None)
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
}
