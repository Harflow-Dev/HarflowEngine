//! The recorded Python outcomes that the engine deliberately does not reproduce, each with the
//! parity ledger row that owns the difference.

/// How the engine's result differs from the recording.
pub enum Expect {
    /// The recording with these `(python, rust, occurrences)` replacements applied to stdout and
    /// stderr; the exit code replaced when given.
    Spans {
        exit: Option<i32>,
        pairs: Vec<(String, String, usize)>,
    },
    /// A different outcome altogether.
    Explicit {
        exit: i32,
        stdout: String,
        stderr: String,
    },
}

/// What the resulting tree is expected to be.
pub enum Tree {
    Recorded,
    /// Exactly what the scenario's files were before the run.
    Unchanged,
    /// The recording without the paths under this prefix.
    Without(&'static str),
}

pub struct Difference {
    pub id: String,
    pub row: &'static str,
    pub reason: &'static str,
    pub expect: Expect,
    pub tree: Tree,
}

const WARNING: &str = "\nwarning: these agent CLIs are not on PATH, so their backends will be unusable: claude, codex, opencode, vibe, agy. Install them, then re-run this command to record their location.\n";
const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const IDENTITY: &str = "  \"product\": \"harflow\",\n  \"format\": \"harflow.setup\",\n  \"v\": 1,\n  \"product_version\": \"<VERSION>\"\n}\n";
const DECODER: &str = "The text inside the parentheses is this engine's JSON reader, not Python's json module; the surrounding text is exact.";
const GATE: &str = "The mutation gate is the blanket worker-marker rule: any of the six marker variables refuses, no live parent is confirmed and the store is never initialized.";
const NAN: &str = "Python's json module accepts NaN and Infinity and writes them back; this engine refuses them as invalid JSON.";
const PATH: &str = "<ROOT>/home/Library/Application Support/Claude/claude_desktop_config.json";

pub fn decoder(id: &str, python: &str, rust: &str, count: usize) -> Difference {
    Difference {
        id: id.to_owned(),
        row: "P28A-2",
        reason: DECODER,
        expect: Expect::Spans {
            exit: None,
            pairs: vec![(python.to_owned(), rust.to_owned(), count)],
        },
        tree: Tree::Recorded,
    }
}

pub fn gate_same_text(id: &str) -> Difference {
    Difference {
        id: id.to_owned(),
        row: "P28B-1",
        reason: GATE,
        expect: Expect::Spans {
            exit: None,
            pairs: Vec::new(),
        },
        tree: Tree::Without("state"),
    }
}

fn gate_refused(id: &str, json: bool) -> Difference {
    let message = format!("Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}");
    let stdout = if json {
        format!(
            "{{\n  \"error\": {{\n    \"code\": \"setup_error\",\n    \"message\": \"{message}\"\n  }},\n{IDENTITY}"
        )
    } else {
        String::new()
    };
    Difference {
        id: id.to_owned(),
        row: "P28B-1",
        reason: GATE,
        expect: Expect::Explicit {
            exit: 1,
            stdout,
            stderr: format!("error: {message}\n"),
        },
        tree: Tree::Unchanged,
    }
}

fn nan() -> Difference {
    let detail = format!(
        "{PATH} is not valid JSON (expected value at line 1 column 7). Refusing to overwrite it \u{2014} fix or move it first."
    );
    Difference {
        id: "merge-nan-literal".to_owned(),
        row: "P28A-4",
        reason: NAN,
        expect: Expect::Explicit {
            exit: 1,
            stdout: format!(
                "server:  <ROOT>/bin/harflow-server\nPATH:    <ROOT>/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin\n\n  Claude desktop app  failed  {detail}\n"
            ),
            stderr: WARNING.to_owned(),
        },
        tree: Tree::Unchanged,
    }
}

pub fn differences() -> Vec<Difference> {
    const KEY: &str = "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)";
    const KEY_RUST: &str = "key must be a string at line 1 column 2";
    let comma = "Expecting property name enclosed in double quotes: line 1 column 9 (char 8)";
    let mut all = vec![
        nan(),
        decoder("config-invalid-json", KEY, KEY_RUST, 1),
        decoder("config-invalid-json-json", KEY, KEY_RUST, 2),
        decoder(
            "config-trailing-comma",
            comma,
            "trailing comma at line 1 column 9",
            1,
        ),
        decoder(
            "config-trailing-comma-json",
            comma,
            "trailing comma at line 1 column 9",
            2,
        ),
        decoder(
            "config-cursor-jsonc-refused",
            "Expecting property name enclosed in double quotes: line 2 column 3 (char 4)",
            "key must be a string at line 2 column 3",
            1,
        ),
        decoder("config-error-does-not-stop-the-other", KEY, KEY_RUST, 1),
        decoder("dry-run-config-error-json", KEY, KEY_RUST, 2),
        decoder("uninstall-config-error", KEY, KEY_RUST, 2),
    ];
    for action in ["install", "uninstall"] {
        for name in ["parent-unconfirmed", "depth-with-valid-id"] {
            all.push(gate_same_text(&format!("gate-{action}-{name}")));
        }
        for name in ["root-task-id-only", "pb-root-task-id-only"] {
            all.push(gate_refused(
                &format!("gate-{action}-{name}"),
                action == "install",
            ));
        }
    }
    all
}
