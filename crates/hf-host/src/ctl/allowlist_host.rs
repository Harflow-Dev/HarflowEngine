//! The production `mcp-allowlist` port: platform effects composed with the interface decoders.
use hf_application::{
    mcp_allowlist::port::AllowlistPort,
    setup::port::{EnvValue, FileRead, RunOutcome, RunRequest},
};
use hf_domain::setup::value::ConfigValue;
use hf_interfaces::setup::{decode, jsonc};
use hf_platform::setup::{files, runner, search};

pub struct HostAllowlist;

impl AllowlistPort for HostAllowlist {
    fn env(&self, name: &str) -> EnvValue {
        match std::env::var_os(name) {
            None => EnvValue::Unset,
            Some(value) => value.into_string().map_or(EnvValue::Other, EnvValue::Utf8),
        }
    }

    fn env_bytes(&self, name: &str) -> Option<Vec<u8>> {
        std::env::var_os(name).map(|value| value.as_encoded_bytes().to_vec())
    }

    fn exists(&self, path: &str) -> Result<bool, String> {
        files::path_exists(path)
    }

    fn read_file(&self, path: &str) -> FileRead {
        files::read_if_exists(path)
    }

    fn which(&self, name: &str) -> Option<String> {
        search::which_env(name)
    }

    fn run(&self, request: &RunRequest) -> RunOutcome {
        runner::run(request, runner::Limits::default())
    }

    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String> {
        jsonc::loads(text)
    }

    fn decode_toml(&self, text: &str) -> Result<ConfigValue, String> {
        decode::toml(text)
    }
}
