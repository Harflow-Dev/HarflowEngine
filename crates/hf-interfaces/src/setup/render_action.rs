//! The install, dry-run and uninstall output: the report table, closing notes, stderr warnings and
//! the `harflow.setup` document whose rows carry the action beside the state after it.
use super::{
    json_out::Out,
    render::{envelope, row_fields},
};
use hf_application::setup::install::InstallReport;
use hf_domain::setup::{
    inspection::{Inspection, is_current},
    outcome::{ClientResult, Status, closing_notes, follow_up},
};

/// `server:` and `PATH:` lines and the blank line before the table.
pub fn install_header(report: &InstallReport) -> String {
    let registration = &report.registration;
    format!(
        "server:  {}\nPATH:    {}\n\n",
        registration.command, registration.path_env
    )
}

fn pad(text: &str, width: usize) -> String {
    let fill = width.saturating_sub(text.chars().count());
    [text, &" ".repeat(fill)].concat()
}

/// `_report`: one row per result, then the commands of a failure and every diagnostic beneath it.
/// Rows are not stripped, so a short status keeps its padding before an empty detail.
pub fn report_human(results: &[ClientResult]) -> String {
    let width = results
        .iter()
        .map(|row| row.client.label().chars().count())
        .max()
        .unwrap_or(0);
    let status_width = results
        .iter()
        .map(|row| row.status.as_str().len())
        .max()
        .unwrap_or(0);
    let indent = " ".repeat(2 + width + 2 + status_width + 2);
    let mut out = String::new();
    for row in results {
        let label = pad(row.client.label(), width);
        let status = pad(row.status.as_str(), status_width);
        out.push_str(&format!("  {label}  {status}  {}\n", row.detail));
        if matches!(row.status, Status::Failed | Status::Unknown) {
            for step in &row.steps {
                out.push_str(&format!("{indent}ran: {step}\n"));
            }
        }
        for line in &row.diagnostics {
            out.push_str(&format!("{indent}{line}\n"));
        }
    }
    out
}

/// What to do next, for the clients that changed, each after a blank line.
pub fn closing_text(results: &[ClientResult]) -> String {
    closing_notes(results)
        .iter()
        .map(|note| format!("\n{note}\n"))
        .collect()
}

/// The warnings an install prints to stderr, after the report.
pub fn install_warnings(report: &InstallReport) -> String {
    let mut out = String::new();
    if report.ephemeral {
        out.push_str(
            "\nwarning: that command lives in a virtualenv, which will break if it is removed.\nInstall it durably instead:\n  uv tool install . --force --no-cache\n  harflow-setup\n",
        );
    }
    if !report.absent_clis.is_empty() {
        out.push_str(&format!(
            "\nwarning: these agent CLIs are not on PATH, so their backends will be unusable: {}. Install them, then re-run this command to record their location.\n",
            report.absent_clis.join(", ")
        ));
    }
    out
}

/// The server and `PATH` the document compares entries with; uninstall has neither.
pub struct Expected<'a> {
    pub server_path: Option<&'a str>,
    pub path_env: Option<&'a str>,
}

fn notes_and_error(
    inspection: &Inspection,
    result: Option<&ClientResult>,
) -> (Option<String>, Vec<String>) {
    let mut error = inspection.error.clone();
    let mut notes = Vec::new();
    if let Some(result) = result {
        if matches!(result.status, Status::Failed | Status::Unknown) {
            error = Some(result.detail.clone());
            notes.extend(result.steps.iter().map(|step| format!("ran: {step}")));
            if let Some(problem) = &inspection.error {
                notes.push(format!("inspect: {problem}"));
            }
        } else {
            notes.push(result.detail.clone());
        }
        notes.extend(result.diagnostics.iter().cloned());
        notes.extend(follow_up(result));
    }
    notes.extend(inspection.notes.iter().cloned());
    (error, notes)
}

fn action_row(inspection: &Inspection, result: Option<&ClientResult>, expected: &Expected) -> Out {
    let current = is_current(inspection, expected.server_path, expected.path_env);
    let (error, notes) = notes_and_error(inspection, result);
    Out::Object(row_fields(
        inspection,
        current,
        result.map(|row| row.status.as_str()),
        error.as_deref(),
        &notes,
    ))
}

/// `json_document` with results: one row per inspected client, after the action.
pub fn action_document(
    inspections: &[Inspection],
    results: &[ClientResult],
    expected: &Expected,
) -> String {
    let rows = inspections
        .iter()
        .map(|inspection| {
            let result = results.iter().rfind(|row| row.client == inspection.client);
            action_row(inspection, result, expected)
        })
        .collect();
    envelope(vec![
        ("server_path", Out::opt_text(expected.server_path)),
        ("clients", Out::Array(rows)),
    ])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use hf_domain::setup::client::ClientId;

    #[test]
    fn rows_pad_to_the_longest_label_and_status_and_keep_trailing_space() {
        let mut failed = ClientResult::failed(ClientId::Cursor, "boom");
        failed.steps = vec!["cursor-agent mcp enable harflow".into()];
        failed.diagnostics = vec![String::new(), "tail".into()];
        let applied = ClientResult::new(ClientId::Codex, Status::NotInstalled, "none");
        let text = report_human(&[applied, failed]);
        let want = "  Codex   not_installed  none\n  Cursor  failed         boom\n                         ran: cursor-agent mcp enable harflow\n                         \n                         tail\n";
        assert_eq!(text, want);
    }

    #[test]
    fn a_failed_action_puts_its_detail_in_error_and_keeps_the_inspect_error_as_a_note() {
        let mut inspection = Inspection::failed(ClientId::Cursor, "inspect broke");
        inspection.installed = Some(true);
        let mut failed = ClientResult::failed(ClientId::Cursor, "wrote x, but enabling failed");
        failed.diagnostics = vec!["tail".into()];
        let (error, notes) = notes_and_error(&inspection, Some(&failed));
        assert_eq!(error.as_deref(), Some("wrote x, but enabling failed"));
        assert_eq!(notes, ["inspect: inspect broke", "tail"]);
    }

    #[test]
    fn an_applied_row_leads_with_its_detail_and_ends_with_the_follow_up_then_inspection_notes() {
        let mut inspection = Inspection::new(ClientId::ClaudeDesktop, Some(true));
        inspection.notes = vec!["read /c".into()];
        let applied = ClientResult::new(ClientId::ClaudeDesktop, Status::Applied, "wrote /c");
        let (error, notes) = notes_and_error(&inspection, Some(&applied));
        assert_eq!(error, None);
        assert_eq!(
            notes,
            [
                "wrote /c",
                "Claude desktop app: restart it to pick up the change.",
                "read /c"
            ]
        );
    }
}
