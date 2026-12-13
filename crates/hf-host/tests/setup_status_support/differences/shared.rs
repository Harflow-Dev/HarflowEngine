//! Differences in the JSON reader shared by the desktop app and Cursor configs.
use super::{DECODER, Difference, LENIENCY, PROP, UNKNOWN_LAUNCH, spans};

/// Messages and values that differ without changing which row reports them.
pub fn json(prefix: &str) -> Vec<Difference> {
    let id = |kind: &str| format!("{prefix}{kind}");
    vec![
        spans(
            &id("invalid-json"),
            "P28A-2",
            DECODER,
            None,
            &[(PROP, "key must be a string at line 1 column 2")],
        ),
        spans(
            &id("args-float"),
            "P28A-5",
            UNKNOWN_LAUNCH,
            None,
            &[("\"command\": \"/s 1.5\"", "\"command\": null")],
        ),
        spans(
            &id("big-integer-arg"),
            "P28A-5",
            UNKNOWN_LAUNCH,
            None,
            &[(
                "\"command\": \"/s 123456789012345678901234567890\"",
                "\"command\": null",
            )],
        ),
        spans(
            &id("bom-prefix"),
            "P28A-4",
            LENIENCY,
            None,
            &[(
                "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)",
                "expected value at line 1 column 1",
            )],
        ),
        spans(
            &id("deep-nesting"),
            "P28A-4",
            LENIENCY,
            None,
            &[(
                "does not contain a JSON object. Refusing to overwrite it.",
                "is not valid JSON (recursion limit exceeded at line 1 column 128). Refusing to overwrite it \\u2014 fix or move it first.",
            )],
        ),
    ]
}

/// Inputs Python's reader accepts and this engine's refuses, so the row becomes an error row.
pub fn leniency(prefix: &str, path: &str) -> Vec<Difference> {
    let invalid = |exc: &str| {
        format!(
            "{path} is not valid JSON ({exc}). Refusing to overwrite it \\u2014 fix or move it first."
        )
    };
    let installed = |command: &str| {
        format!(
            "\"installed\": true,\n      \"command\": \"{command}\",\n      \"current\": null,\n      \"action\": null,\n      \"error\": null,\n      \"notes\": [\n        \"read {path}\"\n      ]"
        )
    };
    let errored = |exc: &str| {
        format!(
            "\"installed\": null,\n      \"command\": null,\n      \"current\": null,\n      \"action\": null,\n      \"error\": \"{}\",\n      \"notes\": []",
            invalid(exc)
        )
    };
    vec![
        spans(
            &format!("{prefix}lone-surrogate-escape"),
            "P28A-4",
            LENIENCY,
            Some(1),
            &[(
                &installed("\\ud800"),
                &errored("unexpected end of hex escape at line 1 column 47"),
            )],
        ),
        spans(
            &format!("{prefix}nan-literal"),
            "P28A-4",
            LENIENCY,
            Some(1),
            &[(
                &installed("/s nan"),
                &errored("expected value at line 1 column 55"),
            )],
        ),
    ]
}
