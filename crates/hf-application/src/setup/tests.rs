//! Status behaviour over a fake port: the branches of each client's inspection.
//! The codex and cursor probes are in `tests_cli`.
use super::{
    port::{EnvValue, FileRead, RunOutcome, RunRequest, SetupPort},
    status::{StatusReport, status},
};
use hf_domain::setup::{client::ClientId, value::ConfigValue};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Default)]
pub(super) struct Fake {
    pub(super) env: BTreeMap<String, EnvValue>,
    pub(super) which: BTreeMap<String, String>,
    pub(super) files: BTreeMap<String, FileRead>,
    pub(super) runs: RefCell<Vec<RunRequest>>,
    pub(super) run: RunOutcome,
    pub(super) platform: String,
}

impl Fake {
    pub(super) fn new() -> Self {
        let mut fake = Self {
            platform: "darwin".into(),
            ..Self::default()
        };
        fake.env.insert("HOME".into(), EnvValue::Utf8("/h".into()));
        fake
    }

    pub(super) fn file(mut self, path: &str, text: &str) -> Self {
        self.files.insert(path.into(), FileRead::Text(text.into()));
        self
    }

    pub(super) fn tool(mut self, name: &str, path: &str) -> Self {
        self.which.insert(name.into(), path.into());
        self
    }
}

impl SetupPort for Fake {
    fn env(&self, name: &str) -> EnvValue {
        self.env.get(name).cloned().unwrap_or(EnvValue::Unset)
    }
    fn platform(&self) -> String {
        self.platform.clone()
    }
    fn current_dir(&self) -> Option<String> {
        Some("/work".into())
    }
    fn which(&self, name: &str) -> Option<String> {
        self.which.get(name).cloned()
    }
    fn is_symlink(&self, _: &str) -> bool {
        false
    }
    fn realpath(&self, path: &str) -> Result<String, String> {
        Ok(path.to_owned())
    }
    fn read_file(&self, path: &str) -> FileRead {
        self.files.get(path).cloned().unwrap_or(FileRead::Missing)
    }
    fn decode_json(&self, text: &str) -> Result<ConfigValue, String> {
        crate::setup::tests::json(text)
    }
    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String> {
        crate::setup::tests::json(text)
    }
    fn decode_toml(&self, _: &str) -> Result<ConfigValue, String> {
        Err("toml is not decoded by this fake".into())
    }
    fn run(&self, request: &RunRequest) -> RunOutcome {
        self.runs.borrow_mut().push(request.clone());
        self.run.clone()
    }
}

/// A stand-in decoder: `{}` and `[]` are empty values, `bad` fails, anything else is not read.
fn json(text: &str) -> Result<ConfigValue, String> {
    match text {
        "{}" => Ok(ConfigValue::Object(BTreeMap::new())),
        "[]" => Ok(ConfigValue::Array(vec![])),
        "bad" => Err("bad json".into()),
        other => Err(format!("fake cannot read {other}")),
    }
}

pub(super) fn rows(fake: &Fake, clients: &[ClientId]) -> StatusReport {
    status(fake, clients, None).unwrap()
}

#[test]
fn unavailable_clients_are_not_inspected_and_say_why() {
    let fake = Fake::new();
    let report = rows(&fake, &[ClientId::Codex, ClientId::Vibe]);
    assert!(fake.runs.borrow().is_empty());
    let first = &report.inspections[0];
    assert_eq!(
        (first.available, first.installed, first.error.clone()),
        (false, None, None)
    );
    assert_eq!(first.notes, ["`codex` is not on PATH"]);
}

#[test]
fn a_missing_server_leaves_the_registration_unknown() {
    let report = rows(&Fake::new(), &[ClientId::ClaudeCode]);
    assert_eq!((report.server_path, report.path_env), (None, None));
}

#[test]
fn the_expected_path_comes_from_the_found_tools_in_backend_order() {
    let fake = Fake::new()
        .tool("harflow-server", "/s/bin/harflow-server")
        .tool("git", "/usr/bin/git")
        .tool("codex", "/c/codex");
    let report = rows(&fake, &[]);
    assert_eq!(report.server_path.as_deref(), Some("/s/bin/harflow-server"));
    assert_eq!(
        report.path_env.as_deref(),
        Some("/s/bin:/c:/usr/bin:/opt/homebrew/bin:/usr/local/bin:/bin:/usr/sbin:/sbin")
    );
}

#[test]
fn a_relative_server_is_made_absolute_against_the_working_directory() {
    let fake = Fake::new().tool("harflow-server", "harflow-server");
    assert_eq!(
        rows(&fake, &[]).server_path.as_deref(),
        Some("/work/harflow-server")
    );
}

#[test]
fn desktop_on_an_unknown_platform_is_unavailable_with_pythons_reason() {
    let mut fake = Fake::new();
    fake.platform = "win32".into();
    let row = &rows(&fake, &[ClientId::ClaudeDesktop]).inspections[0];
    assert!(!row.available && row.error.is_none());
    assert_eq!(
        row.notes,
        ["no known Claude desktop config location for platform 'win32'."]
    );
}

#[test]
fn a_missing_home_is_an_error_row_for_home_based_clients() {
    let mut fake = Fake::new().tool("claude", "/bin/claude");
    fake.env.clear();
    let row = &rows(&fake, &[ClientId::ClaudeCode]).inspections[0];
    assert_eq!(
        row.error.as_deref(),
        Some("Could not determine home directory.")
    );
}

#[test]
fn desktop_config_text_follows_the_blank_and_object_rules() {
    let path = "/h/Library/Application Support/Claude/claude_desktop_config.json";
    let blank = Fake::new().file(path, " \n");
    let row = &rows(&blank, &[ClientId::ClaudeDesktop]).inspections[0];
    assert_eq!(
        (row.installed, row.notes.clone()),
        (Some(false), vec![format!("read {path}")])
    );
    let bad = Fake::new().file(path, "bad");
    let row = &rows(&bad, &[ClientId::ClaudeDesktop]).inspections[0];
    let want = format!(
        "{path} is not valid JSON (bad json). Refusing to overwrite it — fix or move it first."
    );
    assert_eq!(row.error.as_deref(), Some(want.as_str()));
    let array = Fake::new().file(path, "[]");
    let row = &rows(&array, &[ClientId::ClaudeDesktop]).inspections[0];
    assert_eq!(
        row.error.as_deref(),
        Some(format!("{path} does not contain a JSON object. Refusing to overwrite it.").as_str())
    );
}

#[test]
fn a_read_failure_is_a_first_line_error_not_an_absence() {
    let mut fake = Fake::new().tool("claude", "/bin/claude");
    fake.files.insert(
        "/h/.claude.json".into(),
        FileRead::Failed("[Errno 13] Permission denied: '/h/.claude.json'\nmore".into()),
    );
    let row = &rows(&fake, &[ClientId::ClaudeCode]).inspections[0];
    assert_eq!(
        (row.installed, row.error.as_deref()),
        (
            None,
            Some("[Errno 13] Permission denied: '/h/.claude.json'")
        )
    );
}
