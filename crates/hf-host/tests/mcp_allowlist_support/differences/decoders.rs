//! Differences in decoder wording and grammar, and the recordings the engine answers otherwise.
use super::{Difference, explicit, spans};

const WORDING: &str = "The text of the decoder error is this engine's reader (serde_json, the toml crate), not Python's json module or tomlkit; the code and exit are the same.";

type Pairs = &'static [(&'static str, &'static str)];

/// Scenario, then the `(python, engine)` message spans.
const WORDING_ROWS: &[(&str, Pairs)] = &[
    (
        "claude-whitespace-only",
        &[(
            "Expecting value: line 2 column 1 (char 3)",
            "EOF while parsing a value at line 2 column 0",
        )],
    ),
    (
        "antigravity-whitespace-only",
        &[(
            "Expecting value: line 2 column 1 (char 3)",
            "EOF while parsing a value at line 2 column 0",
        )],
    ),
    (
        "codex-invalid-toml-bracket",
        &[(
            "Unexpected end of file at line 1 col 0",
            "unclosed array, expected `]` (at end of document)",
        )],
    ),
    (
        "codex-invalid-toml-word",
        &[
            (
                "Unexpected character: '\\n' at line 1 col 6",
                "key with no value, expected `=` (at line 1, column 7)",
            ),
            (
                "Unexpected character: '\\\\n' at line 1 col 6",
                "key with no value, expected `=` (at line 1, column 7)",
            ),
        ],
    ),
    (
        "codex-invalid-toml-duplicate",
        &[
            (
                "Key \"a\" already exists. at line 2 col 0",
                "duplicate key (at line 2, column 1)",
            ),
            (
                "Key \\\"a\\\" already exists. at line 2 col 0",
                "duplicate key (at line 2, column 1)",
            ),
        ],
    ),
    (
        "claude-invalid-json",
        &[(
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            "key must be a string at line 1 column 2",
        )],
    ),
    (
        "claude-invalid-json-trailing",
        &[(
            "Extra data: line 1 column 4 (char 3)",
            "trailing characters at line 1 column 4",
        )],
    ),
    (
        "antigravity-invalid-json",
        &[(
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            "EOF while parsing an object at line 1 column 1",
        )],
    ),
    (
        "vibe-bare-key-with-space",
        &[
            (
                "Invalid key \"harflow_a b\" at line 1 col 18",
                "unclosed table, expected `]` (at line 1, column 17)",
            ),
            (
                "Invalid key \\\"harflow_a b\\\" at line 1 col 18",
                "unclosed table, expected `]` (at line 1, column 17)",
            ),
        ],
    ),
    (
        "vibe-non-ascii-server",
        &[(
            "Empty table name at line 3 col 7",
            "invalid unquoted key, expected letters, numbers, `-`, `_` (at line 3, column 8)",
        )],
    ),
    (
        "vibe-invalid-toml",
        &[(
            "Unexpected end of file at line 1 col 0",
            "unclosed array, expected `]` (at end of document)",
        )],
    ),
    (
        "opencode-invalid",
        &[(
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            "EOF while parsing an object at line 1 column 1",
        )],
    ),
    (
        "opencode-trailing-comma-after-open",
        &[(
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            "key must be a string at line 1 column 2",
        )],
    ),
    (
        "opencode-double-comma",
        &[(
            "Expecting value: line 1 column 4 (char 3)",
            "expected value at line 1 column 4",
        )],
    ),
];

pub fn decoder_wording() -> Vec<Difference> {
    WORDING_ROWS
        .iter()
        .map(|(id, pairs)| spans(id, "P28D-4", WORDING, None, pairs))
        .collect()
}

/// Scenario, ledger row, reason, exit, stdout and stderr of the engine.
type Answer = (
    &'static str,
    &'static str,
    &'static str,
    i32,
    &'static str,
    &'static str,
);

const ANSWERS: &[Answer] = &[
    (
        "double-dash-only",
        "P28D-6",
        "A bare `--` ends option scanning here; Python reports it as an unrecognized argument.",
        0,
        "Global rules apply to future sessions. Harness deny rules and project overrides still apply.\n",
        "",
    ),
    (
        "prefix-json-usage-error",
        "P28D-6",
        "A usage error answers in JSON for any unique prefix of `--json`; Python only for the exact token.",
        2,
        "{\"error\": {\"code\": \"usage\", \"message\": \"the following arguments are required: --backend\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        "harflow-ctl mcp-allowlist: error: the following arguments are required: --backend\n",
    ),
    (
        "codex-bom",
        "P28D-5",
        "The toml crate skips a leading byte order mark; tomlkit refuses it.",
        0,
        "{\"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"result\": {\"backend\": \"codex\", \"config_path\": \"<ROOT>/home/.codex/config.toml\", \"detail\": \"Global rules apply to future sessions. Harness deny rules and project overrides still apply.\", \"entries\": [\"alpha/b.c\", \"noserver/*\", \"zeta/*\", \"zeta/alpha\"], \"supported\": true}, \"v\": 1}\n",
        "",
    ),
    (
        "claude-nan-literal",
        "P28D-5",
        "Python reads NaN, Infinity, huge exponents and lone surrogates; this engine refuses them as invalid JSON.",
        1,
        "{\"error\": {\"code\": \"allowlist_error\", \"message\": \"expected value at line 1 column 37\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        "harflow-ctl: error: expected value at line 1 column 37\n",
    ),
    (
        "claude-infinity-literal",
        "P28D-5",
        "Python reads NaN, Infinity, huge exponents and lone surrogates; this engine refuses them as invalid JSON.",
        1,
        "{\"error\": {\"code\": \"allowlist_error\", \"message\": \"expected value at line 1 column 7\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        "harflow-ctl: error: expected value at line 1 column 7\n",
    ),
    (
        "claude-float-exponent",
        "P28D-5",
        "Python reads NaN, Infinity, huge exponents and lone surrogates; this engine refuses them as invalid JSON.",
        1,
        "{\"error\": {\"code\": \"allowlist_error\", \"message\": \"number out of range at line 1 column 11\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        "harflow-ctl: error: number out of range at line 1 column 11\n",
    ),
    (
        "claude-lone-surrogate",
        "P28D-5",
        "Python reads NaN, Infinity, huge exponents and lone surrogates; this engine refuses them as invalid JSON.",
        1,
        "{\"error\": {\"code\": \"allowlist_error\", \"message\": \"unexpected end of hex escape at line 1 column 14\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"<VERSION>\", \"v\": 1}\n",
        "harflow-ctl: error: unexpected end of hex escape at line 1 column 14\n",
    ),
];

pub fn answered_otherwise() -> Vec<Difference> {
    ANSWERS
        .iter()
        .map(|(id, row, reason, exit, stdout, stderr)| {
            explicit(id, row, reason, *exit, stdout, stderr)
        })
        .collect()
}
