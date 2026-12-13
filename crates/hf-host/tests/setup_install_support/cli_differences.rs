//! The recorded Python outcomes of the CLI-client corpus that the engine deliberately does not
//! reproduce, each with the parity ledger row that owns the difference.
use super::differences::{Difference, Expect, Tree, decoder, gate_same_text};

const RESTORE_ROW: &str = "Rust adds the restore command to a row that failed on undecodable output after a destructive step; Python's row carries no diagnostic.";
const INDENT: &str = "                       ";
const ADD: &str = "claude mcp add harflow -s user -e PATH=<ROOT>/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin -- <ROOT>/bin/harflow-server";
const DECODE: &str = "invalid start byte\n";

fn restore(id: &str, prefix: &str) -> Difference {
    Difference {
        id: id.to_owned(),
        row: "P28C1-4",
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

pub fn differences() -> Vec<Difference> {
    let mut list = vec![
        restore(
            "replace-remove-non-utf8",
            "if it is gone, restore it with: ",
        ),
        restore("replace-readd-non-utf8", "restore it with: "),
        decoder(
            "inspect-claude-code-bad-config-json",
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            "key must be a string at line 1 column 2",
            1,
        ),
        decoder(
            "inspect-codex-bad-listing-json",
            "Expecting value: line 1 column 1 (char 0)",
            "expected ident at line 1 column 2",
            1,
        ),
    ];
    for client in ["claude-code", "codex", "antigravity"] {
        list.push(gate_same_text(&format!(
            "gate-install-{client}-parent-unconfirmed"
        )));
        list.push(gate_same_text(&format!(
            "gate-uninstall-{client}-parent-unconfirmed"
        )));
    }
    list
}
