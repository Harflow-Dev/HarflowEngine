//! Byte-budgeted ordinary result denial display in existing canonical documents.
use super::ResultDenialReport;
use hf_application::task_runtime::{InvalidIntent, TerminalProjectionFacts};
use hf_domain::task_lifecycle::ExecutionObservation;
use serde_json::{Value, json};
const CAP: usize = 16_384;
fn bytes(value: &Value) -> Result<Vec<u8>, InvalidIntent> {
    serde_json::to_vec(value).map_err(|_| InvalidIntent)
}
fn category(value: &mut Value, report: &ResultDenialReport) {
    if !report.entries.is_empty() {
        value["denial_categories"] = json!(["unclassified"]);
    }
}
fn document(
    base: &Value,
    report: &ResultDenialReport,
    count: usize,
) -> Result<Value, InvalidIntent> {
    let mut value = base.clone();
    category(&mut value, report);
    value["permission_denials"] = json!(&report.entries[..count]);
    let notices = value["notices"].as_array_mut().ok_or(InvalidIntent)?;
    if report.unavailable {
        notices.push(json!("Denial report unavailable."));
    }
    if report.total > count {
        notices.push(json!(format!(
            "Denial entries omitted: {}.",
            report.total - count
        )));
    }
    Ok(value)
}
pub fn terminal_projection_with_denials(
    facts: &TerminalProjectionFacts<'_>,
    summary: Option<&str>,
    report: &ResultDenialReport,
) -> Result<(Vec<u8>, Vec<u8>), InvalidIntent> {
    let baseline = super::terminal_projection_with_intent(facts, None, summary)?;
    let mut base: Value = serde_json::from_slice(&baseline.0).map_err(|_| InvalidIntent)?;
    if bytes(&document(&base, report, 0)?)?.len() > CAP {
        base["summary"] = Value::Null;
    }
    if bytes(&document(&base, report, 0)?)?.len() > CAP {
        base["note"] = json!("Observer identity and metrics unverified.");
        let out = bytes(&document(&base, report, 0)?)?;
        if out.len() > CAP {
            return Err(InvalidIntent);
        }
        return Ok((out.clone(), out));
    }
    let mut selected = document(&base, report, 0)?;
    for count in 1..=report.entries.len().min(32) {
        let next = document(&base, report, count)?;
        if bytes(&next)?.len() > CAP {
            break;
        }
        selected = next;
    }
    let out = bytes(&selected)?;
    Ok((out.clone(), out))
}
pub fn task_finished_with_denials(
    facts: &TerminalProjectionFacts<'_>,
    seq: u64,
    observation: &ExecutionObservation,
    report: &ResultDenialReport,
) -> Result<Vec<u8>, InvalidIntent> {
    let baseline = super::task_finished_observed(facts, seq, observation)?;
    if report.total == 0 {
        return Ok(baseline);
    }
    let mut value: Value = serde_json::from_slice(&baseline).map_err(|_| InvalidIntent)?;
    category(&mut value, report);
    value["permission_denials"] = json!([]);
    value["denials_omitted"] = json!(report.total);
    let mut selected = bytes(&value)?;
    for (index, item) in report.entries.iter().take(32).enumerate() {
        let mut entry = item.clone();
        entry
            .as_object_mut()
            .ok_or(InvalidIntent)?
            .remove("classification_basis");
        value["permission_denials"]
            .as_array_mut()
            .ok_or(InvalidIntent)?
            .push(entry);
        value["denials_omitted"] = json!(report.total - index - 1);
        let candidate = bytes(&value)?;
        if candidate.len() + 1024 > CAP {
            break;
        }
        selected = candidate;
    }
    if selected.len() + 1024 > CAP {
        return Err(InvalidIntent);
    }
    Ok(selected)
}
