//! Status behaviour over a fake port: the branches of each client's inspection.
//! The codex and cursor probes are in `tests_cli`.
use super::{
    port::{CopyOutcome, EnvValue, FileRead, RunOutcome, RunRequest, SetupPort},
    status::{StatusReport, status},
};
use hf_domain::{
    setup::{client::ClientId, value::ConfigValue},
    workflow::json::Json,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
};

#[derive(Default)]
pub(super) struct Fake {
    pub(super) env: BTreeMap<String, EnvValue>,
    pub(super) which: BTreeMap<String, String>,
    pub(super) files: BTreeMap<String, FileRead>,
    pub(super) runs: RefCell<Vec<RunRequest>>,
    pub(super) run: RunOutcome,
    pub(super) platform: String,
    /// Replies for `run`, in order, before `run` itself is used.
    pub(super) scripted: RefCell<VecDeque<RunOutcome>>,
    /// Reads of a path, in order, before `files` is used.
    pub(super) queued: RefCell<BTreeMap<String, VecDeque<FileRead>>>,
    /// Text to ordered value, for the JSON files tests register.
    pub(super) ordered: BTreeMap<String, Json>,
    pub(super) writes: RefCell<Vec<(String, Vec<u8>)>>,
    pub(super) copies: RefCell<Vec<(String, String)>>,
    pub(super) copy_replies: RefCell<VecDeque<CopyOutcome>>,
    pub(super) write_error: Option<String>,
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

    /// A JSON file the install tests can read as text, decode and merge.
    pub(super) fn json_file(mut self, path: &str, value: Json) -> Self {
        let text = compact(&value);
        self.ordered.insert(text.clone(), value);
        self.files.insert(path.into(), FileRead::Text(text));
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
    fn env_bytes(&self, name: &str) -> Option<Vec<u8>> {
        match self.env.get(name) {
            Some(EnvValue::Utf8(text)) => Some(text.clone().into_bytes()),
            Some(EnvValue::Other) => Some(vec![0xff]),
            _ => None,
        }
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
        if let Some(next) = self
            .queued
            .borrow_mut()
            .get_mut(path)
            .and_then(VecDeque::pop_front)
        {
            return next;
        }
        self.files.get(path).cloned().unwrap_or(FileRead::Missing)
    }
    fn decode_json(&self, text: &str) -> Result<ConfigValue, String> {
        match self.ordered.get(text) {
            Some(value) => Ok(config_value(value)),
            None => crate::setup::tests::json(text),
        }
    }
    fn decode_jsonc(&self, text: &str) -> Result<ConfigValue, String> {
        match self.ordered.get(text) {
            Some(value) => Ok(config_value(value)),
            None => crate::setup::tests::json(text),
        }
    }
    fn decode_toml(&self, _: &str) -> Result<ConfigValue, String> {
        Err("toml is not decoded by this fake".into())
    }
    fn run(&self, request: &RunRequest) -> RunOutcome {
        self.runs.borrow_mut().push(request.clone());
        self.scripted
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| self.run.clone())
    }
    fn decode_json_ordered(&self, text: &str) -> Result<Json, String> {
        self.ordered
            .get(text)
            .cloned()
            .ok_or_else(|| format!("fake cannot read {text}"))
    }
    fn render_json(&self, value: &Json) -> String {
        compact(value)
    }
    fn backup_stamp(&self) -> String {
        "20261213-000000".into()
    }
    fn path_exists(&self, path: &str) -> Result<bool, String> {
        Ok(self.files.contains_key(path))
    }
    fn copy_exclusive(&self, from: &str, to: &str) -> CopyOutcome {
        self.copies
            .borrow_mut()
            .push((from.to_owned(), to.to_owned()));
        self.copy_replies
            .borrow_mut()
            .pop_front()
            .unwrap_or(CopyOutcome::Done)
    }
    fn write_atomic(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(error) = &self.write_error {
            return Err(error.clone());
        }
        self.writes
            .borrow_mut()
            .push((path.to_owned(), bytes.to_vec()));
        Ok(())
    }
}

/// A deterministic, compact rendering that stands in for `json.dumps` in these tests.
pub(super) fn compact(value: &Json) -> String {
    match value {
        Json::Null => "null".into(),
        Json::Bool(flag) => flag.to_string(),
        Json::Int(number) => number.text(),
        Json::Float(number) => number.to_string(),
        Json::Str(text) => format!("{text:?}"),
        Json::Array(items) => {
            let parts: Vec<String> = items.iter().map(compact).collect();
            format!("[{}]", parts.join(","))
        }
        Json::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{key:?}:{}", compact(item)))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn config_value(value: &Json) -> ConfigValue {
    match value {
        Json::Null => ConfigValue::Null,
        Json::Bool(flag) => ConfigValue::Bool(*flag),
        Json::Int(number) => ConfigValue::Int(number.to_i64().map_or(0, i128::from)),
        Json::Float(number) => ConfigValue::Float(*number),
        Json::Str(text) => ConfigValue::Text(text.clone()),
        Json::Array(items) => ConfigValue::Array(items.iter().map(config_value).collect()),
        Json::Object(map) => ConfigValue::Object(
            map.iter()
                .map(|(key, item)| (key.to_owned(), config_value(item)))
                .collect(),
        ),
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
