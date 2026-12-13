//! The client registry and `--client` selection, in the order Python reports clients.
use super::pypath::pathlib;
use crate::ctl::text::py_repr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientId {
    ClaudeDesktop,
    ClaudeCode,
    Codex,
    Opencode,
    Vibe,
    Antigravity,
    Cursor,
}

pub const ALL: &str = "all";
pub const SERVER_KEY: &str = "harflow";
pub const SERVER_COMMAND: &str = "harflow-server";

/// Registry order, which is also report order.
pub const CLIENTS: [ClientId; 7] = [
    ClientId::ClaudeDesktop,
    ClientId::ClaudeCode,
    ClientId::Codex,
    ClientId::Opencode,
    ClientId::Vibe,
    ClientId::Antigravity,
    ClientId::Cursor,
];

impl ClientId {
    pub fn key(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "claude-desktop",
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Vibe => "vibe",
            Self::Antigravity => "antigravity",
            Self::Cursor => "cursor",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude desktop app",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Opencode => "Opencode",
            Self::Vibe => "Mistral Vibe",
            Self::Antigravity => "Google Antigravity CLI",
            Self::Cursor => "Cursor",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        CLIENTS.into_iter().find(|client| client.key() == key)
    }
}

/// `sorted(CLIENTS)` as Python prints the list, then the `all` alternative.
fn expected_list() -> String {
    let mut keys: Vec<&str> = CLIENTS.iter().map(|client| client.key()).collect();
    keys.sort_unstable();
    let quoted: Vec<String> = keys.iter().map(|key| py_repr(key)).collect();
    ["[", &quoted.join(", "), "] or ", &py_repr(ALL)].concat()
}

/// The clients named by repeated and comma-separated `--client` values, first mention first.
/// The error text is Python's, with the first unknown name winning.
pub fn parse_selection(values: &[String]) -> Result<Vec<ClientId>, String> {
    if values.is_empty() {
        return Ok(CLIENTS.to_vec());
    }
    let mut chosen: Vec<ClientId> = Vec::new();
    for part in values.iter().flat_map(|value| value.split(',')) {
        let part = super::pystr::strip(part);
        if part.is_empty() {
            continue;
        }
        let additions: Vec<ClientId> = if part == ALL {
            CLIENTS.to_vec()
        } else {
            let found = ClientId::from_key(part).ok_or_else(|| {
                [
                    "unknown client ",
                    &py_repr(part),
                    "; expected one of ",
                    &expected_list(),
                ]
                .concat()
            })?;
            Vec::from([found])
        };
        for client in additions {
            if !chosen.contains(&client) {
                chosen.push(client);
            }
        }
    }
    if chosen.is_empty() {
        return Err(["no clients selected; expected one of ", &expected_list()].concat());
    }
    Ok(chosen)
}

/// The clients named individually in `--client` values, which `all` does not count: for these an
/// absent client is an error rather than a skip. Unknown names were refused by `parse_selection`.
pub fn named_clients(values: &[String]) -> Vec<ClientId> {
    values
        .iter()
        .flat_map(|value| value.split(','))
        .map(super::pystr::strip)
        .filter(|part| *part != ALL)
        .filter_map(ClientId::from_key)
        .collect()
}

/// The message when `--desktop-config` is given without the desktop app selected.
pub fn config_path_without_desktop() -> String {
    [
        "a config path only applies to ",
        ClientId::ClaudeDesktop.label(),
        ", which is not selected.",
    ]
    .concat()
}

/// The path text of `--desktop-config`: `Path(value)`.
pub fn desktop_config_text(value: &str) -> String {
    pathlib(value)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn select(values: &[&str]) -> Result<Vec<&'static str>, String> {
        let owned: Vec<String> = values.iter().map(|v| (*v).to_owned()).collect();
        parse_selection(&owned).map(|chosen| chosen.iter().map(|c| c.key()).collect())
    }

    #[test]
    fn none_selects_every_client_in_registry_order() {
        assert_eq!(select(&[]).unwrap().len(), 7);
        assert_eq!(select(&[]).unwrap()[0], "claude-desktop");
    }

    #[test]
    fn user_order_is_kept_and_duplicates_dropped() {
        assert_eq!(select(&["vibe, codex", "vibe"]).unwrap(), ["vibe", "codex"]);
        let all_after = select(&["vibe", "all"]).unwrap();
        assert_eq!(all_after[0], "vibe");
        assert_eq!(all_after.len(), 7);
    }

    #[test]
    fn all_does_not_name_a_client_but_a_listed_one_stays_named() {
        let values = vec![" codex, all".to_owned(), "".to_owned()];
        assert_eq!(named_clients(&values), [ClientId::Codex]);
        assert!(named_clients(&[]).is_empty());
    }

    #[test]
    fn errors_match_python_text() {
        let unknown = "unknown client 'nope'; expected one of ['antigravity', 'claude-code', 'claude-desktop', 'codex', 'cursor', 'opencode', 'vibe'] or 'all'";
        assert_eq!(select(&["codex", "nope", "other"]).unwrap_err(), unknown);
        assert!(
            select(&[" , "])
                .unwrap_err()
                .starts_with("no clients selected; expected one of [")
        );
        assert!(
            select(&["it's"])
                .unwrap_err()
                .starts_with("unknown client \"it's\";")
        );
    }
}
