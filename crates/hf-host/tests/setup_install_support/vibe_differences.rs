//! The recorded Python outcomes of the Vibe and Opencode corpus that the engine deliberately does
//! not reproduce, each with the parity ledger row that owns the difference.
use super::differences::{Difference, Expect, Tree, decoder, gate_same_text};

const RESTORE_ROW: &str = "Rust adds the restore command to a row that failed on undecodable output after a destructive step; Python's row carries no diagnostic.";
const BACKUP_ROW: &str = "A backup that fails after its file was created leaves a partial file in Python; this engine reads the source first and leaves nothing behind.";
const INDENT: &str = "                        ";
const ADD: &str = "vibe mcp add harflow --transport stdio --command <ROOT>/bin/harflow-server --env PATH=<ROOT>/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const DECODE: &str = "invalid start byte\n";

fn restore(id: &str, prefix: &str) -> Difference {
    Difference {
        id: id.to_owned(),
        row: "P28C2-3",
        reason: RESTORE_ROW,
        expect: Expect::Spans {
            exit: None,
            pairs: vec![(
                DECODE.to_owned(),
                format!("{DECODE}{INDENT}{prefix}{ADD}\n"),
                1,
            )],
        },
        tree: Tree::Recorded,
    }
}

fn backup_failure() -> Difference {
    Difference {
        id: "remove-vibe-backup-failure-stops-before-vibe".to_owned(),
        row: "P28B-3",
        reason: BACKUP_ROW,
        expect: Expect::Spans {
            exit: None,
            pairs: Vec::new(),
        },
        tree: Tree::Without("home/.vibe/config.toml.bak-<STAMP>"),
    }
}

pub fn differences() -> Vec<Difference> {
    const JSON: &str =
        "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)";
    const JSON_RUST: &str = "key must be a string at line 1 column 2";
    let mut list = vec![
        restore(
            "vibe-replace-remove-non-utf8",
            "if it is gone, restore it with: ",
        ),
        restore("vibe-replace-readd-non-utf8", "restore it with: "),
        backup_failure(),
        decoder("remove-opencode-invalid-json", JSON, JSON_RUST, 1),
        decoder(
            "remove-opencode-invalid-json-later-file",
            JSON,
            JSON_RUST,
            1,
        ),
        decoder("inspect-opencode-bad-config-json", JSON, JSON_RUST, 1),
        decoder(
            "inspect-vibe-bad-config-json",
            "Expected ']]' at the end of an array declaration (at end of document)",
            "unclosed array table, expected `]]` (at end of document)",
            1,
        ),
    ];
    for client in ["vibe", "opencode"] {
        list.push(gate_same_text(&format!(
            "gate-install-{client}-parent-unconfirmed"
        )));
        list.push(gate_same_text(&format!(
            "gate-uninstall-{client}-parent-unconfirmed"
        )));
    }
    list
}
