//! The `harflow.setup` documents and the human status table.
use super::json_out::{Out, document};
use hf_application::setup::status::StatusReport;
use hf_domain::{
    ctl::identity::{PRODUCT, PRODUCT_VERSION, SETUP_FORMAT, WIRE_VERSION},
    setup::{
        inspection::{Inspection, is_current},
        pystr,
    },
};

/// The payload members, then the identity members, as the Python `envelope` orders them.
pub(super) fn envelope(mut members: Vec<(&'static str, Out)>) -> String {
    members.push(("product", Out::text(PRODUCT)));
    members.push(("format", Out::text(SETUP_FORMAT)));
    members.push(("v", Out::Int(i64::from(WIRE_VERSION))));
    members.push(("product_version", Out::text(PRODUCT_VERSION)));
    document(&Out::Object(members))
}

fn error_document(code: &str, message: &str) -> String {
    let error = Out::Object(vec![
        ("code", Out::text(code)),
        ("message", Out::text(message)),
    ]);
    envelope(vec![("error", error)])
}

pub fn usage_document(message: &str) -> String {
    error_document("usage", message)
}

pub fn setup_error_document(message: &str) -> String {
    error_document("setup_error", message)
}

/// The members of one client row; `action` is null for `--status`.
pub(super) fn row_fields(
    inspection: &Inspection,
    current: Option<bool>,
    action: Option<&str>,
    error: Option<&str>,
    notes: &[String],
) -> Vec<(&'static str, Out)> {
    vec![
        ("key", Out::text(inspection.client.key())),
        ("available", Out::Bool(inspection.available)),
        ("installed", Out::opt_bool(inspection.installed)),
        ("command", Out::opt_text(inspection.command.as_deref())),
        ("current", Out::opt_bool(current)),
        ("action", Out::opt_text(action)),
        ("error", Out::opt_text(error)),
        ("notes", Out::Array(notes.iter().map(Out::text).collect())),
    ]
}

fn row(inspection: &Inspection, report: &StatusReport) -> Out {
    let current = is_current(
        inspection,
        report.server_path.as_deref(),
        report.path_env.as_deref(),
    );
    Out::Object(row_fields(
        inspection,
        current,
        None,
        inspection.error.as_deref(),
        &inspection.notes,
    ))
}

pub fn status_document(report: &StatusReport) -> String {
    let rows = report
        .inspections
        .iter()
        .map(|inspection| row(inspection, report))
        .collect();
    envelope(vec![
        ("server_path", Out::opt_text(report.server_path.as_deref())),
        ("clients", Out::Array(rows)),
    ])
}

fn state_and_detail(inspection: &Inspection, report: &StatusReport) -> (&'static str, String) {
    if let Some(error) = &inspection.error {
        return ("error", error.clone());
    }
    if !inspection.available {
        return ("unavailable", String::new());
    }
    if inspection.installed != Some(true) {
        return ("not installed", String::new());
    }
    let mut detail = match inspection.command.as_deref() {
        Some(command) if !command.is_empty() => command.to_owned(),
        _ => "(no command recorded)".to_owned(),
    };
    match is_current(
        inspection,
        report.server_path.as_deref(),
        report.path_env.as_deref(),
    ) {
        Some(true) => detail.push_str("  (current)"),
        Some(false) => detail.push_str("  (differs from what install would write)"),
        None => {}
    }
    ("installed", detail)
}

/// The table `harflow-setup --status` prints without `--json`.
pub fn status_human(report: &StatusReport) -> String {
    let server = report
        .server_path
        .clone()
        .unwrap_or_else(|| "`harflow-server` not on PATH".to_owned());
    let mut out = format!("server:  {server}\n\n");
    let width = report
        .inspections
        .iter()
        .map(|row| row.client.label().chars().count())
        .max()
        .unwrap_or(0);
    let indent = " ".repeat(2 + width + 2 + 13 + 2);
    for inspection in &report.inspections {
        let (state, detail) = state_and_detail(inspection, report);
        let label = inspection.client.label();
        let pad = " ".repeat(width - label.chars().count());
        let line = format!("  {label}{pad}  {state:<13}  {detail}");
        out.push_str(line.trim_end_matches(pystr::is_space));
        out.push('\n');
        for note in &inspection.notes {
            out.push_str(&format!("{indent}{note}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use hf_domain::setup::client::ClientId;

    fn report(inspections: Vec<Inspection>) -> StatusReport {
        StatusReport {
            server_path: Some("/s/harflow-server".into()),
            path_env: Some("/s".into()),
            inspections,
        }
    }

    #[test]
    fn human_table_pads_to_the_longest_label_and_indents_notes() {
        let mut absent = Inspection::absent(ClientId::Codex, "read codex mcp list --json");
        absent.available = true;
        let mut unavailable = Inspection::new(ClientId::Cursor, None);
        unavailable.available = false;
        unavailable.notes = vec!["`x` is not on PATH".into()];
        let text = status_human(&report(vec![absent, unavailable]));
        let want = "server:  /s/harflow-server\n\n  Codex   not installed\n                         read codex mcp list --json\n  Cursor  unavailable\n                         `x` is not on PATH\n";
        assert_eq!(text, want);
    }

    #[test]
    fn json_rows_carry_current_and_a_null_action() {
        let mut entry = Inspection::new(ClientId::Vibe, Some(true));
        entry.argv = Some(vec!["/s/harflow-server".into()]);
        entry.command = Some("/s/harflow-server".into());
        entry.path_env = Some("/s".into());
        let text = status_document(&report(vec![entry]));
        assert!(
            text.contains("\"current\": true,\n      \"action\": null,"),
            "{text}"
        );
        assert!(text.ends_with("\"product\": \"harflow\",\n  \"format\": \"harflow.setup\",\n  \"v\": 1,\n  \"product_version\": \"0.0.13+rust\"\n}\n"), "{text}");
    }

    #[test]
    fn error_documents_end_with_the_identity_members() {
        let text = setup_error_document("boom \"x\"");
        assert!(text.starts_with("{\n  \"error\": {\n    \"code\": \"setup_error\",\n    \"message\": \"boom \\\"x\\\"\"\n  },\n  \"product\""));
    }
}
