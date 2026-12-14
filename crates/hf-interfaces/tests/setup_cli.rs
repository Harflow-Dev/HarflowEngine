//! The order in which `harflow-setup` checks its input, over a port with no tools and no files.
use hf_application::setup::port::{
    CopyOutcome, EnvValue, FileRead, RunOutcome, RunRequest, SetupPort,
};
use hf_domain::{setup::value::ConfigValue, workflow::json::Json};
use hf_interfaces::setup::cli::{Outcome, run};
use std::collections::BTreeMap;

struct Bare(BTreeMap<&'static str, &'static str>);

impl SetupPort for Bare {
    fn env(&self, name: &str) -> EnvValue {
        self.0
            .get(name)
            .map_or(EnvValue::Unset, |value| EnvValue::Utf8((*value).to_owned()))
    }
    fn env_bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).map(|value| value.as_bytes().to_vec())
    }
    fn platform(&self) -> String {
        "linux".into()
    }
    fn current_dir(&self) -> Option<String> {
        Some("/".into())
    }
    fn which(&self, _: &str) -> Option<String> {
        None
    }
    fn is_symlink(&self, _: &str) -> bool {
        false
    }
    fn realpath(&self, path: &str) -> Result<String, String> {
        Ok(path.to_owned())
    }
    fn read_file(&self, _: &str) -> FileRead {
        FileRead::Missing
    }
    fn decode_json(&self, _: &str) -> Result<ConfigValue, String> {
        Err("unused".into())
    }
    fn decode_jsonc(&self, _: &str) -> Result<ConfigValue, String> {
        Err("unused".into())
    }
    fn decode_toml(&self, _: &str) -> Result<ConfigValue, String> {
        Err("unused".into())
    }
    fn run(&self, _: &RunRequest) -> RunOutcome {
        RunOutcome::default()
    }
    fn decode_json_ordered(&self, _: &str) -> Result<Json, String> {
        Err("unused".into())
    }
    fn render_json(&self, _: &Json) -> String {
        String::new()
    }
    fn backup_stamp(&self) -> String {
        "20261213-000000".into()
    }
    fn path_exists(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn copy_exclusive(&self, _: &str, _: &str) -> CopyOutcome {
        CopyOutcome::Done
    }
    fn write_atomic(&self, _: &str, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

fn outcome(env: &[(&'static str, &'static str)], args: &[&str]) -> Outcome {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    run(&args, &Bare(env.iter().copied().collect()))
}

const HOME: (&str, &str) = ("HOME", "/h");

#[test]
fn help_is_served_before_anything_else_is_checked() {
    let result = outcome(&[("HARFLOW_STATE_ROOT", "rel")], &["-h"]);
    assert_eq!((result.code, result.stderr.as_str()), (0, ""));
    assert!(result.stdout.starts_with("usage: harflow-setup [-h]"));
}

#[test]
fn state_root_is_checked_before_the_dry_run_conflict_and_selection() {
    let invalid = "harflow-setup: error: Invalid state root: HARFLOW_STATE_ROOT must be a nonempty absolute path without NUL characters\n";
    for args in [
        &["--status", "--dry-run"][..],
        &["--status", "--client", "nope"][..],
    ] {
        let result = outcome(&[("HARFLOW_STATE_ROOT", "")], args);
        assert_eq!((result.code, result.stderr.as_str()), (2, invalid));
    }
}

#[test]
fn the_dry_run_conflict_precedes_selection_errors() {
    let result = outcome(&[HOME], &["--status", "--dry-run", "--client", "nope"]);
    assert_eq!(result.code, 2);
    assert_eq!(
        result.stderr,
        "harflow-setup: error: --dry-run only applies to install, not to --status or --uninstall\n"
    );
}

#[test]
fn selection_and_desktop_config_errors_precede_the_run() {
    let unknown = outcome(&[HOME], &["--client", "nope"]);
    assert_eq!(unknown.code, 1);
    assert!(
        unknown
            .stderr
            .starts_with("error: unknown client 'nope'; expected one of [")
    );
    let config = outcome(&[HOME], &["--client", "codex", "--desktop-config", "x"]);
    assert_eq!(
        config.stderr,
        "error: a config path only applies to Claude desktop app, which is not selected.\n"
    );
    // Every client is served now, so a default selection runs: nothing is on `PATH` here, so each
    // row is skipped and the exit is success.
    let ran = outcome(&[HOME], &["--uninstall"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("skipped"), "{}", ran.stdout);
}

#[test]
fn a_json_token_anywhere_selects_the_envelope_even_as_an_option_value() {
    let result = outcome(&[HOME], &["--client", "--json"]);
    assert_eq!(result.code, 2);
    assert!(
        result
            .stdout
            .contains("\"message\": \"argument --client: expected one argument\""),
        "{}",
        result.stdout
    );
}

#[test]
fn status_reports_every_client_in_registry_order_and_exits_zero_when_all_are_absent() {
    let result = outcome(&[HOME], &["--status", "--json"]);
    assert_eq!(result.code, 0);
    let keys: Vec<&str> = result
        .stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("\"key\": \""))
        .collect();
    assert_eq!(keys.len(), 7);
    assert!(keys[0].starts_with("claude-desktop") && keys[6].starts_with("cursor"));
}
