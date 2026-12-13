//! What one client's configuration says about the Harflow server, and the rules over it.
use super::{client::ClientId, shlex, value::ConfigValue};

/// `installed: None` means "could not tell"; it is never folded into `Some(false)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Inspection {
    pub client: ClientId,
    pub installed: Option<bool>,
    pub command: Option<String>,
    pub path_env: Option<String>,
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub available: bool,
    pub argv: Option<Vec<String>>,
}

impl Inspection {
    pub fn new(client: ClientId, installed: Option<bool>) -> Self {
        Self {
            client,
            installed,
            command: None,
            path_env: None,
            error: None,
            notes: Vec::new(),
            available: true,
            argv: None,
        }
    }

    pub fn failed(client: ClientId, error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            ..Self::new(client, None)
        }
    }

    pub fn absent(client: ClientId, note: impl Into<String>) -> Self {
        Self {
            notes: Vec::from([note.into()]),
            ..Self::new(client, Some(false))
        }
    }

    pub fn with_notes(mut self, notes: Vec<String>) -> Self {
        self.notes = notes;
        self
    }
}

/// The launch as one readable string: the bare executable when there are no arguments.
pub fn display_command(argv: Option<&[String]>) -> Option<String> {
    match argv {
        None | Some([]) => None,
        Some([only]) => Some(only.clone()),
        Some(parts) => Some(shlex::join(parts)),
    }
}

/// The argument list of a `{command, args}` entry. `args` that is false-like means none; a
/// truthy non-list, or an element that is not a plain scalar, leaves the launch unknown.
fn launch_argv(entry: &ConfigValue) -> Option<Vec<String>> {
    let command = entry.get("command").and_then(ConfigValue::as_text)?;
    let args = match entry.get("args") {
        None => Vec::new(),
        Some(value) if value.is_falsy() => Vec::new(),
        Some(ConfigValue::Array(items)) => items.clone(),
        Some(_) => return None,
    };
    let mut argv = Vec::from([command.to_owned()]);
    for arg in &args {
        argv.push(arg.scalar_text()?);
    }
    Some(argv)
}

/// Reads a `{"command", "args", "env": {"PATH"}}` entry, as the desktop app, Claude Code, vibe,
/// Cursor and Codex's `transport` store it.
pub fn entry_inspection(client: ClientId, entry: &ConfigValue, location: &str) -> Inspection {
    let note = ["read ", location].concat();
    if entry.as_object().is_none() {
        let mut row = Inspection::failed(
            client,
            ["the entry in ", location, " is not an object"].concat(),
        );
        row.installed = Some(true);
        row.notes = Vec::from([note]);
        return row;
    }
    let argv = launch_argv(entry);
    let path_env = entry
        .get("env")
        .and_then(|env| env.get("PATH"))
        .and_then(ConfigValue::as_text)
        .map(str::to_owned);
    Inspection {
        command: display_command(argv.as_deref()),
        path_env,
        notes: Vec::from([note]),
        argv,
        ..Inspection::new(client, Some(true))
    }
}

/// Whether the stored entry launches exactly what install would write now; `None` when that
/// cannot be said.
pub fn is_current(
    inspection: &Inspection,
    server: Option<&str>,
    path_env: Option<&str>,
) -> Option<bool> {
    if inspection.installed != Some(true) || inspection.error.is_some() {
        return None;
    }
    let launched: Vec<String> = match (&inspection.argv, &inspection.command) {
        (Some(argv), _) => argv.clone(),
        (None, Some(command)) => Vec::from([command.clone()]),
        (None, None) => return None,
    };
    let server = server?;
    Some(launched == [server] && inspection.path_env.as_deref() == path_env)
}

/// Status exits 1 only when some inspection could not be completed.
pub fn status_exit_code(inspections: &[Inspection]) -> i32 {
    i32::from(inspections.iter().any(|row| row.error.is_some()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use std::collections::BTreeMap;

    fn object(pairs: &[(&str, ConfigValue)]) -> ConfigValue {
        ConfigValue::Object(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    fn text(value: &str) -> ConfigValue {
        ConfigValue::Text(value.to_owned())
    }

    #[test]
    fn plain_entry_records_command_and_path() {
        let entry = object(&[
            ("command", text("/s")),
            ("env", object(&[("PATH", text("/p"))])),
        ]);
        let row = entry_inspection(ClientId::ClaudeCode, &entry, "/c.json");
        assert_eq!(row.command.as_deref(), Some("/s"));
        assert_eq!(row.path_env.as_deref(), Some("/p"));
        assert_eq!(row.notes, ["read /c.json"]);
        assert_eq!(is_current(&row, Some("/s"), Some("/p")), Some(true));
        assert_eq!(is_current(&row, Some("/s"), Some("/q")), Some(false));
        assert_eq!(is_current(&row, None, Some("/p")), None);
    }

    #[test]
    fn arguments_are_folded_into_the_command() {
        let entry = object(&[
            ("command", text("/a b/s")),
            (
                "args",
                ConfigValue::Array(vec![
                    text("x"),
                    ConfigValue::Int(1),
                    ConfigValue::Bool(true),
                    ConfigValue::Null,
                ]),
            ),
        ]);
        let row = entry_inspection(ClientId::Vibe, &entry, "w");
        assert_eq!(row.command.as_deref(), Some("'/a b/s' x 1 True None"));
        assert_eq!(is_current(&row, Some("/a b/s"), None), Some(false));
    }

    #[test]
    fn odd_shapes_leave_the_launch_unknown() {
        let non_list = object(&[("command", text("/s")), ("args", text("x"))]);
        assert_eq!(
            entry_inspection(ClientId::Vibe, &non_list, "w").command,
            None
        );
        let falsy = object(&[("command", text("/s")), ("args", ConfigValue::Int(0))]);
        assert_eq!(
            entry_inspection(ClientId::Vibe, &falsy, "w")
                .command
                .as_deref(),
            Some("/s")
        );
        let float = object(&[
            ("command", text("/s")),
            ("args", ConfigValue::Array(vec![ConfigValue::Float(1.5)])),
        ]);
        assert_eq!(entry_inspection(ClientId::Vibe, &float, "w").argv, None);
        let no_command = object(&[("args", ConfigValue::Array(vec![]))]);
        assert_eq!(
            entry_inspection(ClientId::Vibe, &no_command, "w").command,
            None
        );
    }

    #[test]
    fn non_object_entry_is_an_error_row_marked_installed() {
        let row = entry_inspection(ClientId::Cursor, &text("x"), "/c");
        assert_eq!(row.installed, Some(true));
        assert_eq!(
            row.error.as_deref(),
            Some("the entry in /c is not an object")
        );
        assert_eq!(status_exit_code(&[row]), 1);
    }

    #[test]
    fn current_needs_an_installed_error_free_row() {
        let absent = Inspection::absent(ClientId::Codex, "n");
        assert_eq!(is_current(&absent, Some("/s"), None), None);
        assert_eq!(status_exit_code(&[absent]), 0);
    }
}
