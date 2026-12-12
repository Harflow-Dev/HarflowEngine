#![allow(dead_code)]
//! Scratch roots, bounded runs of the built `harflow-ctl` and store seeding shared by the
//! workflow definition path tests.
use hf_storage::{Change, DefinitionRows, Limits, Store};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant, SystemTime},
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub struct Scratch {
    pub base: PathBuf,
}

impl Scratch {
    pub fn new(tag: &str) -> Self {
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("hf-wf-{tag}-{}-{number}", std::process::id()));
        fs::create_dir_all(base.join("home")).unwrap();
        fs::create_dir_all(base.join("work")).unwrap();
        // The temporary directory is a symlink on macOS; roots must not be.
        Self {
            base: fs::canonicalize(&base).unwrap(),
        }
    }

    pub fn root(&self) -> PathBuf {
        self.base.join("state")
    }

    pub fn write(&self, name: &str, text: &str) -> String {
        let path = self.base.join("work").join(name);
        fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }

    /// Every entry under the scratch base with its kind, size and modification time.
    pub fn tree(&self) -> BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)> {
        tree_under(&self.base)
    }
}

/// As `Scratch::tree`, for any path.
pub fn tree_under(path: &Path) -> BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)> {
    let mut entries = BTreeMap::new();
    visit(path, &mut entries);
    entries
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn visit(path: &Path, entries: &mut BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>) {
    let info = fs::symlink_metadata(path).unwrap();
    entries.insert(
        path.to_path_buf(),
        (info.is_dir(), info.len(), info.modified().ok()),
    );
    if info.is_dir() {
        for child in fs::read_dir(path).unwrap() {
            visit(&child.unwrap().path(), entries);
        }
    }
}

#[derive(Debug)]
pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn command(scratch: &Scratch, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"));
    command
        .args(args)
        .current_dir(scratch.base.join("work"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", scratch.root())
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Starts the ctl with `stdin` written (and closed) from another thread.
pub fn spawn(scratch: &Scratch, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Child {
    let mut child = command(scratch, args, env).spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let bytes = stdin.to_vec();
    // The ctl may refuse before reading everything: a broken pipe is not a failure here.
    std::thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
    });
    child
}

pub fn finish(child: Child) -> Ran {
    let output = child.wait_with_output().unwrap();
    Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

pub fn ctl_env(scratch: &Scratch, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Ran {
    finish(spawn(scratch, args, stdin, env))
}

pub fn ctl(scratch: &Scratch, args: &[&str]) -> Ran {
    ctl_env(scratch, args, b"", &[])
}

/// A valid definition document with an optional extra top-level description.
pub fn definition(name: &str, description: Option<&str>) -> String {
    let description = description.map_or(String::new(), |text| {
        format!(", \"description\": \"{text}\"")
    });
    format!(
        "{{\"name\": \"{name}\", \"routing_mode\": \"explicit\", \"orchestrator\": \
         {{\"backend\": \"claude\", \"fallbacks\": []}}, \"nodes\": [{{\"id\": \"start\", \
         \"type\": \"start\"}}, {{\"id\": \"work\", \"type\": \"agent\", \"role\": \"task\", \
         \"purpose\": \"p\", \"instructions\": \"do it\", \"agent\": {{\"backend\": \
         \"claude\", \"fallbacks\": []}}, \"freedom\": \"read_only\", \"execution_mode\": \
         \"headless\"}}, {{\"id\": \"end\", \"type\": \"end\"}}], \"connections\": \
         [{{\"id\": \"c0\", \"source\": \"start\", \"target\": \"work\"}}, {{\"id\": \"c1\", \
         \"source\": \"work\", \"target\": \"end\"}}]{description}}}"
    )
}

/// A definition whose only workflow node refers to the stored workflow `id`.
pub fn parent_definition(name: &str, id: &str) -> String {
    format!(
        "{{\"name\": \"{name}\", \"routing_mode\": \"explicit\", \"orchestrator\": \
         {{\"backend\": \"claude\", \"fallbacks\": []}}, \"nodes\": [{{\"id\": \"start\", \
         \"type\": \"start\"}}, {{\"id\": \"child\", \"type\": \"workflow\", \"purpose\": \
         \"nested\", \"workflow_ref\": {{\"workflow_id\": \"{id}\"}}, \"orchestrator_mode\": \
         \"child\", \"child_session_policy\": \"fresh\", \"instructions\": \"run it\"}}, \
         {{\"id\": \"end\", \"type\": \"end\"}}], \"connections\": [{{\"id\": \"c0\", \
         \"source\": \"start\", \"target\": \"child\"}}, {{\"id\": \"c1\", \"source\": \
         \"child\", \"target\": \"end\"}}]}}"
    )
}

/// Saves `text` as `name` through a definition file and returns the run.
pub fn save(scratch: &Scratch, name: &str, text: &str, extra: &[&str]) -> Ran {
    let path = scratch.write(&format!("{name}.json"), text);
    let mut args = vec![
        "workflow-save",
        name,
        "--definition",
        path.as_str(),
        "--json",
    ];
    args.extend_from_slice(extra);
    ctl(scratch, &args)
}

/// The text of a string value of a `"key": "value"` pair in rendered JSON.
pub fn string_field(text: &str, key: &str) -> String {
    let marker = format!("\"{key}\": \"");
    let start = text
        .find(&marker)
        .unwrap_or_else(|| panic!("{key} in {text}"))
        + marker.len();
    text[start..].split('"').next().unwrap().to_string()
}

pub fn workflow_id(saved: &Ran) -> String {
    assert_eq!(saved.code, 0, "{saved:?}");
    string_field(&saved.stdout, "workflow_id")
}

/// The names the ctl lists, in order.
pub fn names(scratch: &Scratch) -> Vec<String> {
    let listed = ctl(scratch, &["workflow-list", "--json"]);
    assert_eq!(listed.code, 0, "{listed:?}");
    let mut found = Vec::new();
    let mut rest = listed.stdout.as_str();
    // Top-level names of the listed definitions open each element: `{"name": "x", "routing_mode"`.
    while let Some(at) = rest.find("{\"name\": \"") {
        rest = &rest[at + 10..];
        let name = rest.split('"').next().unwrap();
        if rest[name.len()..].starts_with("\", \"routing_mode\"") {
            found.push(name.to_string());
        }
    }
    found
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(120)
}

/// Runs `action` in one write transaction of the root's catalog rows, opened directly.
pub fn with_rows<R>(
    root: &Path,
    action: impl FnOnce(&mut DefinitionRows<'_>) -> hf_storage::Result<R>,
) -> R {
    let store = Store::open_with(
        root,
        Limits::default(),
        deadline(),
        hf_platform::lease::shared(),
        hf_host::task_runtime::store_options::suppressed(),
    )
    .unwrap();
    store
        .workflow_definitions_write(deadline(), |rows| action(rows).map(Change::Changed))
        .unwrap()
        .unwrap()
}

/// The stored document bytes of `name`, if any.
pub fn stored(root: &Path, name: &str) -> Option<Vec<u8>> {
    with_rows(root, |rows| rows.get(name))
}

/// Stored document text of a saved definition, renamed, re-identified and padded: `base` is
/// the stored text of a definition saved as `flow`, and `old_id` its workflow id. The
/// document is padded through its description to `size` bytes when `size` is given.
pub fn variant(base: &str, old_id: &str, name: &str, id: &str, size: Option<usize>) -> Vec<u8> {
    let text = base
        .replacen("\"name\": \"flow\"", &format!("\"name\": \"{name}\""), 1)
        .replace(old_id, id);
    let Some(size) = size else {
        return text.into_bytes();
    };
    assert!(
        text.contains("\"description\": \"\""),
        "no description in {text}"
    );
    let pad = size
        .checked_sub(text.len())
        .expect("size is below the base document");
    text.replacen(
        "\"description\": \"\"",
        &format!("\"description\": \"{}\"", "a".repeat(pad)),
        1,
    )
    .into_bytes()
}

/// A unique 32-character lowercase hexadecimal id for the `index`th seeded row.
pub fn seed_id(index: usize) -> String {
    format!("{index:032x}")
}

/// Serializes the heavy cases of one test binary: each builds and reads a large catalog.
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
