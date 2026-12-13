//! The recorded Python outcomes that the engine deliberately does not reproduce, each with the
//! parity ledger row that owns the difference. A span pair replaces the Python text with the
//! exact text this engine writes; nothing outside the listed span may differ.
mod shared;

/// How the engine's output differs from the recording.
pub enum Expect {
    /// The recording with these `(python, rust)` span replacements applied to stdout and stderr,
    /// and the exit code replaced when given.
    Spans {
        exit: Option<i32>,
        pairs: Vec<(String, String)>,
    },
    /// A different outcome altogether.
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

const NOT_YET: &str = "install and uninstall are not available in this engine yet";
const PY_MISSING_SERVER: &str = "`harflow-server` is not on PATH. Install it first:\n  uv tool install . --force --no-cache\nthen re-run this command.";
const IDENTITY: &str = "  \"product\": \"harflow\",\n  \"format\": \"harflow.setup\",\n  \"v\": 1,\n  \"product_version\": \"<VERSION>\"\n}\n";
pub(super) const DECODER: &str = "The text inside the parentheses is this engine's JSON reader, not Python's json module; the surrounding text is exact.";
const TOML: &str = "The text inside the parentheses is the toml crate's message, given tomllib's `(at line L, column C)` suffix; the grammar is TOML 1.1, tomllib 3.11's is 1.0.";
pub(super) const LENIENCY: &str = "Python's json module accepts NaN, lone surrogate escapes and nesting to the recursion limit and reports its own BOM text; this engine refuses them as invalid JSON.";
pub(super) const UNKNOWN_LAUNCH: &str = "An argument that is a float or an integer beyond 64 bits makes the launch unknown (command null, current null) where Python prints its text.";
const ABBREVIATIONS: &str =
    "Unique-prefix abbreviations of long options are not accepted; the option is unrecognized.";
const REFUSED: &str = "Install, uninstall and dry-run are refused until their slices land.";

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

fn error_document(code: &str, message: &str) -> String {
    format!(
        "{{\n  \"error\": {{\n    \"code\": \"{code}\",\n    \"message\": \"{message}\"\n  }},\n{IDENTITY}"
    )
}

fn refusal(
    id: &str,
    row: &'static str,
    reason: &'static str,
    exit: i32,
    stdout: String,
    stderr: String,
) -> Difference {
    Difference {
        id: id.to_owned(),
        row,
        reason,
        expect: Expect::Explicit {
            exit,
            stdout,
            stderr,
        },
    }
}

fn abbreviation(id: &str, message: &str, json: bool) -> Difference {
    let stdout = if json {
        error_document("usage", message)
    } else {
        String::new()
    };
    refusal(
        id,
        "P28A-6",
        ABBREVIATIONS,
        2,
        stdout,
        format!("harflow-setup: error: {message}\n"),
    )
}

fn refusals() -> Vec<Difference> {
    let escaped = PY_MISSING_SERVER.replace('\n', "\\n");
    let missing = |id: &str, json: bool| {
        let plain = (PY_MISSING_SERVER, NOT_YET);
        let both = [plain, (&escaped, NOT_YET)];
        spans(
            id,
            "P28A-1",
            REFUSED,
            None,
            if json { &both } else { &both[..1] },
        )
    };
    vec![
        missing("install-no-server", false),
        missing("install-no-server-json", true),
        missing("dry-run-no-server", true),
        refusal(
            "uninstall-empty-home",
            "P28A-1",
            REFUSED,
            1,
            error_document("setup_error", NOT_YET),
            format!("error: {NOT_YET}\n"),
        ),
        abbreviation("abbrev-stat", "unrecognized arguments: --stat", false),
        abbreviation(
            "abbrev-js-with-status",
            "unrecognized arguments: --js",
            false,
        ),
        abbreviation(
            "abbrev-client-equals",
            "unrecognized arguments: --cl=codex",
            true,
        ),
        spans(
            "abbrev-ambiguous-d",
            "P28A-6",
            ABBREVIATIONS,
            None,
            &[(
                "ambiguous option: --d could match --desktop-config, --dry-run",
                "unrecognized arguments: --d",
            )],
        ),
    ]
}

pub(super) const PROP: &str =
    "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)";
const VALUE: &str = "Expecting value: line 1 column 1 (char 0)";

fn json_decoders() -> Vec<Difference> {
    let one = |id: &str, from: &str, to: &str| spans(id, "P28A-2", DECODER, None, &[(from, to)]);
    vec![
        one(
            "desktop-human-error",
            PROP,
            "key must be a string at line 1 column 2",
        ),
        one(
            "desktop-default-invalid",
            PROP,
            "key must be a string at line 1 column 2",
        ),
        one(
            "claude-code-empty-file",
            VALUE,
            "EOF while parsing a value at line 1 column 0",
        ),
        one(
            "claude-code-invalid-json",
            PROP,
            "EOF while parsing an object at line 1 column 1",
        ),
        one("codex-not-json", VALUE, "expected ident at line 1 column 2"),
        one(
            "codex-empty-output",
            VALUE,
            "EOF while parsing a value at line 1 column 0",
        ),
        one(
            "opencode-invalid-json",
            PROP,
            "EOF while parsing an object at line 1 column 1",
        ),
        one(
            "opencode-trailing-comma-after-open",
            PROP,
            "key must be a string at line 1 column 2",
        ),
        one(
            "opencode-double-comma",
            "Expecting value: line 1 column 4 (char 3)",
            "expected value at line 1 column 4",
        ),
        one(
            "opencode-after-error-first-file",
            PROP,
            "EOF while parsing an object at line 1 column 1",
        ),
        one(
            "antigravity-empty-file",
            VALUE,
            "EOF while parsing a value at line 1 column 0",
        ),
        one(
            "antigravity-invalid-json",
            "Expecting value: line 1 column 2 (char 1)",
            "EOF while parsing a list at line 1 column 1",
        ),
        one(
            "antigravity-human-error",
            "Expecting value: line 1 column 2 (char 1)",
            "EOF while parsing a list at line 1 column 1",
        ),
    ]
}

fn toml_decoders() -> Vec<Difference> {
    let toml = |id: &str, from: &str, to: &str| spans(id, "P28A-3", TOML, None, &[(from, to)]);
    vec![
        toml(
            "vibe-invalid-toml",
            "Invalid value (at line 1, column 8)",
            "string values must be quoted, expected literal string (at line 1, column 8)",
        ),
        toml(
            "vibe-cr-only",
            "Expected newline or end of document after a statement (at line 1, column 16)",
            "carriage return must be followed by newline, expected newline (at line 1, column 17)",
        ),
        toml(
            "vibe-invalid-toml-late-line",
            "Expected '=' after a key in a key/value pair (at line 3, column 2)",
            "key with no value, expected `=` (at line 3, column 2)",
        ),
        toml(
            "vibe-duplicate-key",
            "Cannot overwrite a value (at line 2, column 6)",
            "duplicate key (at line 2, column 1)",
        ),
        spans(
            "vibe-args-float",
            "P28A-5",
            UNKNOWN_LAUNCH,
            None,
            &[(
                "\"command\": \"/s 1.5\",\n      \"current\": false,",
                "\"command\": null,\n      \"current\": null,",
            )],
        ),
    ]
}

fn decoders() -> Vec<Difference> {
    let mut all = json_decoders();
    all.extend(toml_decoders());
    all
}

pub fn differences() -> Vec<Difference> {
    let mut all = refusals();
    all.extend(decoders());
    for (prefix, path) in [
        ("desktop-", "<ROOT>/cfg/desktop.json"),
        ("cursor-config-", "<ROOT>/home/.cursor/mcp.json"),
    ] {
        all.extend(shared::json(prefix));
        all.extend(shared::leniency(prefix, path));
    }
    all
}
