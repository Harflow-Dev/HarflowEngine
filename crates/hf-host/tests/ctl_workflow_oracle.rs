#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the recorded Python reference runs of the workflow definition paths against the
//! built `harflow-ctl` on temporary roots. Only `product_version`, generated `workflow_id`
//! values, `updated_at` values and `definition_sha256` digests (of definitions that carry
//! those ids and times) are normalized; ids that were captured are compared as placeholders,
//! `legacy-` derived ids and every other digest exactly. Every other recorded
//! difference is listed in `DIFFERENCES`, each with its reason.
use hf_domain::workflow::json::Json;
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// How the engine's output differs from the recording, in normalized form.
enum Expect {
    /// The recorded refusal with its message replaced.
    Message(&'static str),
    /// A different outcome altogether.
    Explicit {
        exit: i32,
        stdout: &'static str,
        stderr: &'static str,
    },
}

/// One recorded step where the engine deliberately differs from the reference.
struct Difference {
    case: &'static str,
    step: usize,
    reason: &'static str,
    expect: Expect,
}

const MISSING: &str = "A missing definition has no file path in a SQLite store: the engine reports the catalog message `Workflow NAME not found` where the reference prints the path of the absent file.";
const PARSE: &str = "The reference reports Python's json.loads text; the engine reports its own reader's text for the same position.";
const UNKNOWN_BACKEND: &str = "R10A-D1: an unknown backend is an ordinary validation refusal, valid:false with exit 0, where the reference escapes with exit 1.";
const NOT_OBJECT: &str = "R10A-D1: a definition that is not an object is refused with the validation text; the reference fails with a Python TypeError text.";

const USAGE_KEYS: &str = "Usage error documents are written by the existing ctl renderer with sorted keys, as for every other ctl command; the reference writes its envelope order.";

const DIFFERENCES: &[Difference] = &[
    Difference {
        case: "usage",
        step: 0,
        reason: USAGE_KEYS,
        expect: Expect::Explicit {
            exit: 2,
            stdout: "{\"error\": {\"code\": \"usage\", \"message\": \"the following arguments are required: --definition\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
            stderr: "harflow-ctl workflow-save: error: the following arguments are required: --definition\n",
        },
    },
    Difference {
        case: "validate",
        step: 7,
        reason: UNKNOWN_BACKEND,
        expect: Expect::Explicit {
            exit: 0,
            stdout: "{\"v\": 1, \"result\": {\"valid\": false, \"error\": \"unknown backend 'nonesuch'; expected one of ['antigravity', 'claude', 'codex', 'cursor', 'opencode', 'vibe']\"}, \"product\": \"harflow\", \"format\": \"harflow.ctl\", \"product_version\": \"<VERSION>\"}\n",
            stderr: "",
        },
    },
    Difference {
        case: "validate",
        step: 8,
        reason: PARSE,
        expect: Expect::Message("Expecting value: line 1 column 2 (char 1)"),
    },
    Difference {
        case: "empty-root",
        step: 3,
        reason: MISSING,
        expect: Expect::Message("Workflow flow not found"),
    },
    Difference {
        case: "empty-root",
        step: 5,
        reason: MISSING,
        expect: Expect::Message("Workflow flow not found"),
    },
    Difference {
        case: "crud",
        step: 8,
        reason: MISSING,
        expect: Expect::Message("Workflow missing not found"),
    },
    Difference {
        case: "crud",
        step: 9,
        reason: MISSING,
        expect: Expect::Message("Workflow missing not found"),
    },
    Difference {
        case: "crud",
        step: 11,
        reason: MISSING,
        expect: Expect::Message("Workflow flow not found"),
    },
    Difference {
        case: "save-refusals",
        step: 7,
        reason: NOT_OBJECT,
        expect: Expect::Message("Workflow definition must be an object"),
    },
    Difference {
        case: "s09-definitions",
        step: 6,
        reason: MISSING,
        expect: Expect::Message("Workflow s09-definition not found"),
    },
    Difference {
        case: "s09-parallel-nested",
        step: 8,
        reason: MISSING,
        expect: Expect::Message("Workflow s09-child not found"),
    },
];

/// The recorded outcome with the message of its refusal replaced.
fn with_message(recorded: &(i32, String, String), message: &str) -> (i32, String, String) {
    let line = recorded
        .2
        .trim_end()
        .strip_prefix("harflow-ctl: error: ")
        .unwrap();
    (
        recorded.0,
        recorded.1.replace(line, message),
        format!("harflow-ctl: error: {message}\n"),
    )
}

fn fixture() -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workflow_r10b/ctl.json");
    let text = fs::read_to_string(path).expect("fixture is readable");
    parse_with(
        &text,
        Limits {
            max_bytes: usize::MAX,
            max_depth: 4096,
        },
    )
    .expect("fixture is valid JSON")
}

fn get<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or(&Json::Null)
}

fn text<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    get(value, key).as_str()
}

fn items<'a>(value: &'a Json, key: &str) -> &'a [Json] {
    get(value, key).as_array().map_or(&[], Vec::as_slice)
}

fn substitute(value: &str, ids: &BTreeMap<String, String>, work: &Path) -> String {
    let mut out = value.replace("{work}", work.to_str().unwrap());
    for (name, id) in ids {
        out = out.replace(&format!("{{id:{name}}}"), id);
    }
    out
}

fn generalize(value: &str, ids: &BTreeMap<String, String>, work: &Path) -> String {
    let mut out = value.to_string();
    for (name, id) in ids {
        out = out.replace(id, &format!("{{id:{name}}}"));
    }
    out.replace(work.to_str().unwrap(), "{work}")
}

/// Replaces the value after `marker` up to the next of `ends`.
fn mask(text: &str, marker: &str, ends: &[char], with: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        let stop = tail.find(|c| ends.contains(&c)).unwrap_or(tail.len());
        out.push_str(with);
        rest = &tail[stop..];
    }
    out.push_str(rest);
    out
}

/// The value after `marker` up to a quote, replaced when it is 32 or 64 lowercase hex
/// characters; `legacy-` ids and anything else stay and are compared exactly.
fn mask_hex_field(text: &str, marker: &str, length: usize, with: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        let stop = tail.find('"').unwrap_or(tail.len());
        let value = &tail[..stop];
        let generated = value.len() == length
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        out.push_str(if generated { with } else { value });
        rest = &tail[stop..];
    }
    out.push_str(rest);
    out
}

/// Only the known nondeterministic fields: the product version, the generated workflow ids
/// of saved definitions, update times, and the digests of definitions that carry those ids
/// and times (a pinned dependency's `definition_sha256`).
fn normalize(text: &str) -> String {
    let text = mask(text, "\"product_version\": \"", &['"'], "<VERSION>");
    let text = mask(&text, "\"updated_at\": ", &[',', '}', '\n'], "<TIME>");
    let text = mask_hex_field(&text, "\"workflow_id\": \"", 32, "<ID>");
    mask_hex_field(&text, "\"definition_sha256\": \"", 64, "<SHA>")
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

struct Scratch {
    base: PathBuf,
}

impl Scratch {
    fn new(case: &str) -> Self {
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("hf-wf-oracle-{}-{number}", std::process::id()));
        fs::create_dir_all(base.join("home")).unwrap();
        fs::create_dir_all(base.join(case)).unwrap();
        Self {
            base: fs::canonicalize(&base).unwrap(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct Ran {
    exit: i32,
    stdout: String,
    stderr: String,
}

fn run(scratch: &Scratch, work: &Path, argv: &[String], stdin: Option<&str>) -> Ran {
    let mut command = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"));
    command
        .args(argv)
        .current_dir(work)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", work.join("root"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(stdin.unwrap_or_default().as_bytes())
        .unwrap();
    drop(pipe);
    let output = child.wait_with_output().unwrap();
    Ran {
        exit: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn captured_id(stdout: &str) -> String {
    let document = parse_with(
        stdout,
        Limits {
            max_bytes: usize::MAX,
            max_depth: 4096,
        },
    )
    .unwrap();
    let result = match get(&document, "result") {
        Json::Null => &document,
        other => other,
    };
    text(result, "workflow_id").unwrap().to_string()
}

fn replay_case(case: &Json) -> Vec<String> {
    let id = text(case, "id").unwrap();
    let scratch = Scratch::new(id);
    let work = scratch.base.join(id);
    let mut ids = BTreeMap::new();
    let mut failures = Vec::new();
    for (index, step) in items(case, "steps").iter().enumerate() {
        if let Some(files) = get(step, "write").as_object() {
            for (name, body) in files.iter() {
                let body = body.as_str().unwrap();
                match body.strip_prefix("hex:") {
                    Some(hex) => fs::write(work.join(name), unhex(hex)).unwrap(),
                    None => fs::write(work.join(name), substitute(body, &ids, &work)).unwrap(),
                }
            }
        }
        let argv: Vec<String> = items(step, "argv")
            .iter()
            .map(|arg| substitute(arg.as_str().unwrap(), &ids, &work))
            .collect();
        let stdin = text(step, "stdin").map(|text| substitute(text, &ids, &work));
        let ran = run(&scratch, &work, &argv, stdin.as_deref());
        if let (Some(name), 0) = (text(step, "capture"), ran.exit) {
            ids.insert(name.to_string(), captured_id(&ran.stdout));
        }
        let actual = (
            ran.exit,
            normalize(&generalize(&ran.stdout, &ids, &work)),
            normalize(&generalize(&ran.stderr, &ids, &work)),
        );
        let recorded = (
            i32::try_from(get(step, "exit").as_int().and_then(|n| n.to_i64()).unwrap()).unwrap(),
            normalize(text(step, "stdout").unwrap()),
            normalize(text(step, "stderr").unwrap()),
        );
        let difference = DIFFERENCES
            .iter()
            .find(|entry| entry.case == id && entry.step == index);
        let expected = match difference.map(|entry| &entry.expect) {
            Some(Expect::Message(message)) => with_message(&recorded, message),
            Some(Expect::Explicit {
                exit,
                stdout,
                stderr,
            }) => (*exit, (*stdout).to_string(), (*stderr).to_string()),
            None => recorded.clone(),
        };
        if actual != expected {
            failures.push(format!(
                "{id} step {index} {argv:?}\n  expected {expected:?}\n  recorded {recorded:?}\n  actual   {actual:?}"
            ));
        }
    }
    failures
}

#[test]
fn recorded_reference_runs_replay() {
    let document = fixture();
    let mut failures = Vec::new();
    for case in items(&document, "cases") {
        failures.extend(replay_case(case));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_listed_difference_names_a_recorded_step() {
    let document = fixture();
    for entry in DIFFERENCES {
        let case = items(&document, "cases")
            .iter()
            .find(|case| text(case, "id") == Some(entry.case))
            .unwrap_or_else(|| panic!("unknown case {}", entry.case));
        assert!(entry.step < items(case, "steps").len(), "{}", entry.reason);
        assert!(!entry.reason.is_empty());
    }
}
