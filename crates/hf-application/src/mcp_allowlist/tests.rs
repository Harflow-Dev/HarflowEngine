use super::{edit::*, port::AllowlistPort, read::*};
use crate::setup::port::{EnvValue, FileRead, RunOutcome, RunRequest};
use hf_domain::{mcp_allowlist::backend::Backend, setup::value::ConfigValue};
use std::{cell::Cell, collections::HashMap};

#[derive(Default)]
struct Fake {
    env: HashMap<String, Vec<u8>>,
    files: HashMap<String, FileRead>,
    exists: Vec<String>,
    exists_error: Option<String>,
    which: Option<String>,
    outcome: RunOutcome,
    touched: Cell<u32>,
}

impl AllowlistPort for Fake {
    fn env(&self, name: &str) -> EnvValue {
        match self.env.get(name) {
            None => EnvValue::Unset,
            Some(bytes) => String::from_utf8(bytes.clone()).map_or(EnvValue::Other, EnvValue::Utf8),
        }
    }
    fn env_bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.env.get(name).cloned()
    }
    fn exists(&self, path: &str) -> Result<bool, String> {
        self.touched.set(self.touched.get() + 1);
        if let Some(message) = &self.exists_error {
            return Err(message.clone());
        }
        Ok(self.exists.iter().any(|p| p == path))
    }
    fn read_file(&self, path: &str) -> FileRead {
        self.touched.set(self.touched.get() + 1);
        self.files.get(path).cloned().unwrap_or(FileRead::Missing)
    }
    fn which(&self, _name: &str) -> Option<String> {
        self.touched.set(self.touched.get() + 1);
        self.which.clone()
    }
    fn run(&self, _request: &RunRequest) -> RunOutcome {
        self.touched.set(self.touched.get() + 1);
        self.outcome.clone()
    }
    fn decode_jsonc(&self, _text: &str) -> Result<ConfigValue, String> {
        Ok(ConfigValue::Object(Default::default()))
    }
    fn decode_toml(&self, _text: &str) -> Result<ConfigValue, String> {
        Ok(ConfigValue::Object(Default::default()))
    }
}

fn fake(pairs: &[(&str, &str)]) -> Fake {
    let mut value = Fake::default();
    for (key, text) in pairs {
        value.env.insert((*key).into(), text.as_bytes().to_vec());
    }
    value
}

fn path_of(f: &Fake, backend: Backend) -> String {
    read(f, backend).unwrap().config_path
}

#[test]
fn config_paths_follow_overrides_and_pathlib() {
    let f = fake(&[
        ("HOME", "/h//x/./"),
        ("CODEX_HOME", ""),
        ("CLAUDE_CONFIG_DIR", "rel"),
    ]);
    assert_eq!(path_of(&f, Backend::Codex), "config.toml");
    assert_eq!(path_of(&f, Backend::Claude), "rel/settings.json");
    assert_eq!(path_of(&f, Backend::Vibe), "/h/x/.vibe/config.toml");
    assert_eq!(
        path_of(&f, Backend::Antigravity),
        "/h/x/.gemini/antigravity-cli/settings.json"
    );
    assert_eq!(path_of(&f, Backend::Cursor), "/h/x/.cursor/mcp.json");
    let root = fake(&[("CODEX_HOME", "/"), ("VIBE_HOME", "//x/y")]);
    assert_eq!(path_of(&root, Backend::Codex), "/config.toml");
    assert_eq!(path_of(&root, Backend::Vibe), "//x/y/config.toml");
}

#[test]
fn home_is_needed_only_without_an_override() {
    let none = Fake::default();
    assert_eq!(
        read(&none, Backend::Codex).unwrap_err().0,
        "Could not determine home directory."
    );
    let over = fake(&[("CODEX_HOME", "/c")]);
    assert_eq!(path_of(&over, Backend::Codex), "/c/config.toml");
    let mut bad = fake(&[("HOME", "/h")]);
    bad.env.insert("VIBE_HOME".into(), vec![0xff]);
    assert_eq!(
        read(&bad, Backend::Vibe).unwrap_err().0,
        "VIBE_HOME is not valid UTF-8"
    );
}

#[test]
fn an_existence_error_is_not_absence() {
    let mut f = fake(&[("HOME", "/h")]);
    f.exists_error =
        Some("[Errno 13] Permission denied: '/h/.config/opencode/opencode.jsonc'".into());
    assert_eq!(
        read(&f, Backend::Opencode).unwrap_err().0,
        "[Errno 13] Permission denied: '/h/.config/opencode/opencode.jsonc'"
    );
}

#[test]
fn opencode_prefers_an_existing_jsonc_and_cursor_reads_nothing() {
    let mut f = fake(&[("HOME", "/h")]);
    f.exists.push("/h/.config/opencode/opencode.jsonc".into());
    assert_eq!(
        path_of(&f, Backend::Opencode),
        "/h/.config/opencode/opencode.jsonc"
    );
    let cursor = read(&fake(&[("HOME", "/h")]), Backend::Cursor).unwrap();
    assert!(!cursor.supported && cursor.entries.is_empty());
}

fn probe(outcome: RunOutcome) -> String {
    let mut f = fake(&[("HOME", "/h")]);
    f.which = Some("/bin/opencode".into());
    f.outcome = outcome;
    read(&f, Backend::Opencode).map_or_else(|e| e.0, |a| format!("{} {}", a.supported, a.detail))
}

fn ok(stdout: &str) -> RunOutcome {
    RunOutcome {
        exit: Some(0),
        stdout: stdout.as_bytes().to_vec(),
        ..RunOutcome::default()
    }
}

#[test]
fn opencode_probe_states() {
    let unverified = "false Could not verify the installed OpenCode permissions schema.";
    assert!(probe(ok("1.18.34")).starts_with("true Global"));
    assert!(probe(ok("2.0.1")).contains("different permissions schema"));
    assert!(probe(ok("99999999999999999999999.0")).contains("different permissions schema"));
    assert_eq!(probe(ok("unknown")), unverified);
    assert_eq!(
        probe(RunOutcome {
            exit: Some(1),
            ..ok("1.2.0")
        }),
        unverified
    );
    assert_eq!(
        probe(RunOutcome {
            exit: Some(-9),
            ..ok("1.2.0")
        }),
        unverified
    );
    assert_eq!(probe(RunOutcome::default()), unverified);
    for flaw in [
        RunOutcome {
            overflow: true,
            ..ok("1.2.0")
        },
        RunOutcome {
            capture_incomplete: true,
            ..ok("1.2.0")
        },
        RunOutcome {
            capture_error: Some("x".into()),
            ..ok("1.2.0")
        },
        RunOutcome {
            cleanup_error: Some("x".into()),
            ..ok("1.2.0")
        },
        RunOutcome {
            timed_out: true,
            ..ok("1.2.0")
        },
        RunOutcome {
            launch_error: Some("x".into()),
            ..ok("1.2.0")
        },
    ] {
        assert_eq!(probe(flaw), unverified);
    }
    let bad = RunOutcome {
        stdout: vec![0xff],
        ..ok("")
    };
    assert!(probe(bad).contains("can't decode byte 0xff"));
}

#[test]
fn missing_opencode_is_unsupported_before_any_file_read() {
    let f = fake(&[("HOME", "/h")]);
    let answer = read(&f, Backend::Opencode).unwrap();
    assert!(!answer.supported);
    assert_eq!(
        answer.detail,
        "Install OpenCode before editing its native approval configuration."
    );
    assert_eq!(f.touched.get(), 2, "one exists() check and one which()");
}

#[test]
fn file_failures_are_allowlist_errors() {
    let mut f = fake(&[("CODEX_HOME", "/c")]);
    f.files.insert(
        "/c/config.toml".into(),
        FileRead::Failed("[Errno 21] Is a directory: '/c/config.toml'".into()),
    );
    assert_eq!(
        read(&f, Backend::Codex).unwrap_err().0,
        "[Errno 21] Is a directory: '/c/config.toml'"
    );
}

#[test]
fn edits_pass_the_marker_gate_then_refuse_without_touching_anything() {
    let human = Fake::default();
    let refusal = refuse_edit(&human);
    assert_eq!(refusal.code(), "human_only");
    assert_eq!(
        refusal.message(),
        "Only a verified human may change global MCP approval rules: positive human verification is not available in this engine yet"
    );
    let marked = fake(&[("HARFLOW_TASK_ID", "0123")]);
    let refusal = refuse_edit(&marked);
    assert_eq!(refusal.code(), "caller_undecidable");
    assert!(
        refusal
            .message()
            .starts_with("HARFLOW_TASK_ID/PB_TASK_ID parent is missing")
    );
    for malformed in [
        fake(&[("PB_DEPTH", "x")]),
        fake(&[("HARFLOW_ROOT_TASK_ID", "1")]),
    ] {
        assert_eq!(refuse_edit(&malformed).code(), "caller_undecidable");
    }
    assert_eq!(human.touched.get() + marked.touched.get(), 0);
}
