//! The result tree of a scenario root, as the oracle records it: every path except `bin/`,
//! `argv.log` and `reply/`, with kind, mode and contents, after normalization.
use crate::setup_status_support::{Root, get, text};
use hf_domain::workflow::json::Json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub path: String,
    pub kind: String,
    pub mode: String,
    pub body: String,
}

const SKIP: [&str; 3] = ["bin", "argv.log", "reply"];

fn is_stamp(bytes: &[u8]) -> bool {
    bytes.len() >= 15
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'-'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
}

/// `.bak-YYYYmmdd-HHMMSS` with an optional `.N` becomes `.bak-<STAMP>`.
fn stamps(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(".bak-") {
        let (head, tail) = rest.split_at(at + 5);
        out.push_str(head);
        if is_stamp(tail.as_bytes()) {
            out.push_str("<STAMP>");
            let mut after = &tail[15..];
            if let Some(number) = after.strip_prefix('.') {
                let digits = number.bytes().take_while(u8::is_ascii_digit).count();
                if (1..=2).contains(&digits) {
                    after = &number[digits..];
                }
            }
            rest = after;
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// `/.<name>.<8 of [a-z0-9_]>'` becomes `/.<name>.<TMP>'`.
fn temp_names(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("/.") {
        let (head, tail) = rest.split_at(at + 2);
        out.push_str(head);
        let name_len = tail
            .find(['/', '\'', '\n'])
            .filter(|end| tail[*end..].starts_with('\''))
            .unwrap_or(0);
        let name = &tail[..name_len];
        let fits = name.len() >= 10
            && name.as_bytes()[name.len() - 9] == b'.'
            && name.as_bytes()[name.len() - 8..]
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_');
        if fits {
            out.push_str(&name[..name.len() - 8]);
            out.push_str("<TMP>");
            rest = &tail[name_len..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

pub fn normalize(text: &str, root: &Root) -> String {
    let text = text.replace(root.text(), "<ROOT>");
    let marker = "\"product_version\": \"";
    let text = match text.find(marker) {
        None => text,
        Some(at) => {
            let start = at + marker.len();
            let end = text[start..].find('"').map_or(text.len(), |n| start + n);
            format!("{}<VERSION>{}", &text[..start], &text[end..])
        }
    };
    temp_names(&stamps(&text))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn entry(root: &Root, path: &Path, relative: &str) -> Entry {
    let meta = fs::symlink_metadata(path).unwrap();
    let mode = format!("{:04o}", meta.permissions().mode() & 0o7777);
    let (kind, mode, body) = if meta.file_type().is_symlink() {
        let target = fs::read_link(path).unwrap();
        let target = normalize(target.to_str().unwrap(), root);
        ("link", String::new(), format!("target:{target}"))
    } else if meta.is_dir() {
        ("dir", mode, String::new())
    } else {
        let body = match fs::read(path) {
            Err(_) => "unreadable".to_owned(),
            Ok(bytes) => match String::from_utf8(bytes.clone()) {
                Ok(text) => format!("text:{}", normalize(&text, root)),
                Err(_) => format!("hex:{}", hex(&bytes)),
            },
        };
        ("file", mode, body)
    };
    Entry {
        path: normalize(relative, root),
        kind: kind.to_owned(),
        mode,
        body,
    }
}

fn walk(root: &Root, folder: &Path, out: &mut Vec<Entry>) {
    for item in fs::read_dir(folder).unwrap() {
        let path = item.unwrap().path();
        let relative = path
            .strip_prefix(&root.0)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        if SKIP.contains(&relative.split('/').next().unwrap()) {
            continue;
        }
        out.push(entry(root, &path, &relative));
        if fs::symlink_metadata(&path).unwrap().is_dir() {
            walk(root, &path, out);
        }
    }
}

pub fn snapshot(root: &Root) -> Vec<Entry> {
    let mut out = Vec::new();
    walk(root, &root.0, &mut out);
    out.sort();
    out
}

/// The recorded tree in the spelling of this platform.
pub fn recorded(list: &Json, spell: &dyn Fn(&str) -> String) -> Vec<Entry> {
    let mut out: Vec<Entry> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let kind = text(item, "kind").unwrap().to_owned();
            let body = if let Some(value) = text(item, "text") {
                format!("text:{}", spell(value))
            } else if let Some(value) = text(item, "hex") {
                format!("hex:{value}")
            } else if let Some(value) = text(item, "target") {
                format!("target:{}", spell(value))
            } else if get(item, "unreadable").is_some() {
                "unreadable".to_owned()
            } else {
                String::new()
            };
            Entry {
                path: spell(text(item, "path").unwrap()),
                mode: text(item, "mode").unwrap_or("").to_owned(),
                kind,
                body,
            }
        })
        .collect();
    out.sort();
    out
}

const MAC_DIR: &str = "home/Library/Application Support/Claude";
const LINUX_DIR: &str = "home/.config/Claude";

/// The Linux spelling of recorded text: the default desktop config location.
pub fn linux_spelling(text: &str) -> String {
    text.replace(
        "Library/Application Support/Claude/claude_desktop_config.json",
        ".config/Claude/claude_desktop_config.json",
    )
}

/// The macOS-recorded tree as Linux creates it. The ancestor chain differs, not just the file
/// name: `home/Library` becomes `home/.config`, `home/Library/Application Support` has no
/// counterpart, and everything under `.../Claude` moves to `home/.config/Claude`.
pub fn to_linux(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = entries
        .into_iter()
        .filter(|entry| entry.path != "home/Library/Application Support")
        .map(|mut entry| {
            if entry.path == "home/Library" {
                entry.path = "home/.config".to_owned();
            } else if let Some(rest) = entry.path.strip_prefix(MAC_DIR) {
                entry.path = format!("{LINUX_DIR}{rest}");
            }
            entry.body = linux_spelling(&entry.body);
            entry
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: &str, body: &str) -> Entry {
        Entry {
            path: path.to_owned(),
            kind: kind.to_owned(),
            mode: "0755".to_owned(),
            body: body.to_owned(),
        }
    }

    #[test]
    fn the_linux_translation_replaces_the_whole_ancestor_chain() {
        let mac = vec![
            entry("home", "dir", ""),
            entry("home/Library", "dir", ""),
            entry("home/Library/Application Support", "dir", ""),
            entry("home/Library/Application Support/Claude", "dir", ""),
            entry(
                "home/Library/Application Support/Claude/claude_desktop_config.json.bak-<STAMP>",
                "file",
                "text:wrote <ROOT>/home/Library/Application Support/Claude/claude_desktop_config.json",
            ),
            entry("home/.cursor", "dir", ""),
        ];
        let paths: Vec<String> = to_linux(mac).into_iter().map(|e| e.path).collect();
        assert_eq!(
            paths,
            [
                "home",
                "home/.config",
                "home/.config/Claude",
                "home/.config/Claude/claude_desktop_config.json.bak-<STAMP>",
                "home/.cursor"
            ]
        );
    }

    #[test]
    fn the_linux_translation_spells_recorded_text_too() {
        let moved = to_linux(vec![entry(
            "home/x",
            "file",
            "text:/r/Library/Application Support/Claude/claude_desktop_config.json",
        )]);
        assert_eq!(
            moved[0].body,
            "text:/r/.config/Claude/claude_desktop_config.json"
        );
    }

    #[test]
    fn stamps_and_temp_names_are_masked() {
        assert_eq!(
            stamps("x.bak-20261213-174418 y.bak-20261213-174418.1 z.bak-x"),
            "x.bak-<STAMP> y.bak-<STAMP> z.bak-x"
        );
        assert_eq!(
            temp_names("[Errno 13] Permission denied: '/d/.c.json.8q5z20zn'"),
            "[Errno 13] Permission denied: '/d/.c.json.<TMP>'"
        );
        assert_eq!(temp_names("'/d/.c.json'"), "'/d/.c.json'");
    }
}
