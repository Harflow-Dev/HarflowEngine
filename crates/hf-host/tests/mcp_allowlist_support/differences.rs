//! The recorded Python outcomes that the engine deliberately does not reproduce, each with the
//! parity ledger row that owns the difference.
mod decoders;

/// How the engine's output differs from the recording.
pub enum Expect {
    /// The recording with these `(python, rust)` span replacements applied to stdout and stderr,
    /// and the exit code replaced when given. Each span must occur in the recording.
    Spans {
        exit: Option<i32>,
        pairs: Vec<(String, String)>,
    },
    /// A different outcome altogether; stdout is given in Python's member order.
    Explicit {
        exit: i32,
        stdout: String,
        stderr: String,
    },
}

pub struct Difference {
    pub id: String,
    pub row: &'static str,
    pub reason: &'static str,
    pub expect: Expect,
}

pub(super) fn spans(
    id: &str,
    row: &'static str,
    reason: &'static str,
    exit: Option<i32>,
    pairs: &[(&str, &str)],
) -> Difference {
    let pairs = pairs
        .iter()
        .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
        .collect();
    Difference {
        id: id.to_owned(),
        row,
        reason,
        expect: Expect::Spans { exit, pairs },
    }
}

pub(super) fn explicit(
    id: &str,
    row: &'static str,
    reason: &'static str,
    exit: i32,
    stdout: &str,
    stderr: &str,
) -> Difference {
    Difference {
        id: id.to_owned(),
        row,
        reason,
        expect: Expect::Explicit {
            exit,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        },
    }
}

const PYTHON_REASON: &str = "it could not be established that no agent is running this (the process table could not be read (ps failed or was denied), so this process's ancestry cannot be checked)";
const RUST_REASON: &str = "positive human verification is not available in this engine yet";
const HUMAN_ONLY: &str = "Edits are refused as human_only after the mutation gate until positive human verification exists; Python's reason text depends on its process-ancestry probe.";
const FOREIGN: &str = "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const ROOT_MARKER: &str = "The engine's mutation gate refuses any worker marker, including the root task ids; Python's four-key gate lets a root-only marker through to human_only.";
const NO_STORE: &str =
    "The engine opens no store for a refused edit, so a foreign store marker is not reported.";

fn document(code: &str, message: &str) -> String {
    format!(
        "{{\"v\": 1, \"error\": {{\"code\": \"{code}\", \"message\": \"{message}\"}}, \"product\": \"harflow\", \"format\": \"harflow.ctl\", \"product_version\": \"<VERSION>\"}}\n"
    )
}

fn refused(id: &str, reason: &'static str, code: &str, message: &str) -> Difference {
    let stdout = if id.ends_with("-text") {
        String::new()
    } else {
        document(code, message)
    };
    let stderr = format!("harflow-ctl: error: {message}\n");
    explicit(id, "P28D-3", reason, 1, &stdout, &stderr)
}

/// A human edit that Python reaches `human_only` for with a reason of its own.
fn human_reason(id: &str) -> bool {
    let gate = id.starts_with("edit-gate-");
    let usage = matches!(id, "edit-both-before-gate" | "edit-bad-state-root");
    (id.starts_with("edit-") && !gate && !usage && !id.starts_with("edit-read-"))
        || id == "allow-negative-number-value"
}

/// Every difference from the recording, given the ids the recording holds.
pub fn differences(ids: &[&str]) -> Vec<Difference> {
    let mut listed = Vec::new();
    for id in ids {
        if id.contains("root-task-id-only") || id.starts_with("edit-gate-root-empty") {
            listed.push(refused(id, ROOT_MARKER, "caller_undecidable", FOREIGN));
        } else if *id == "edit-gate-foreign-store" {
            let message = format!(
                "Only a verified human may change global MCP approval rules: {RUST_REASON}"
            );
            listed.push(refused(id, NO_STORE, "human_only", &message));
        } else if human_reason(id) {
            listed.push(spans(
                id,
                "P28D-1",
                HUMAN_ONLY,
                None,
                &[(PYTHON_REASON, RUST_REASON)],
            ));
        }
    }
    listed.push(spans(
        "vibe-name-table-reached",
        "P28D-7",
        "A TOML inline table is read as a table, so tomlkit's `InlineTable` is spelled `Table`.",
        None,
        &[("'InlineTable' and", "'Table' and")],
    ));
    listed.extend(decoders::decoder_wording());
    listed.extend(decoders::answered_otherwise());
    listed
}
