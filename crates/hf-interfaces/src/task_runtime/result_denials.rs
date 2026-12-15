//! Reduced display facts from a strictly admitted ordinary root result.
use hf_application::task_runtime::InvalidIntent;
use serde_json::{Value, json};
#[derive(Clone, Debug, Default)]
pub struct ResultDenialReport {
    pub(super) entries: Vec<Value>,
    pub(super) total: usize,
    pub(super) unavailable: bool,
}
pub(super) fn identity(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 800
            && s.chars().count() <= 200
            && !s.chars().any(char::is_control)
    })
}
/// Bounded display version from an already accepted root init line.
pub fn accepted_init_version(line: &[u8]) -> Result<Option<String>, InvalidIntent> {
    let value: Value = serde_json::from_slice(line).map_err(|_| InvalidIntent)?;
    if value["type"] != "system"
        || value["subtype"] != "init"
        || !value["parent_tool_use_id"].is_null()
    {
        return Err(InvalidIntent);
    }
    Ok(identity(&value["claude_code_version"]).map(str::to_owned))
}
impl ResultDenialReport {
    pub fn display_needed(&self) -> bool {
        self.total != 0 || self.unavailable
    }

    pub fn from_result_line(line: &[u8], version: Option<&str>) -> Result<Self, InvalidIntent> {
        let value: Value = serde_json::from_slice(line).map_err(|_| InvalidIntent)?;
        if value["type"] != "result"
            || value["subtype"] != "success"
            || value["is_error"] != false
            || !value["parent_tool_use_id"].is_null()
        {
            return Err(InvalidIntent);
        }
        let mut report = Self::default();
        let list = match value.get("permission_denials") {
            None | Some(Value::Null) => return Ok(report),
            Some(Value::Array(items)) => items,
            _ => {
                report.unavailable = true;
                return Ok(report);
            }
        };
        if list.len() > 128 {
            return Err(InvalidIntent);
        }
        let version = version.filter(|v| {
            !v.is_empty()
                && v.len() <= 800
                && v.chars().count() <= 200
                && !v.chars().any(char::is_control)
        });
        for item in list {
            let Some((id, name)) = identity(&item["tool_use_id"]).zip(identity(&item["tool_name"]))
            else {
                report.total += 1;
                continue;
            };
            if let Some(prior) = report.entries.iter_mut().find(|v| v["tool_use_id"] == id) {
                prior["tool_name"] = json!(name);
                continue;
            }
            let mut entry = crate::claude_ndjson::result_only_unclassified(version);
            entry.insert("tool_use_id".into(), json!(id));
            entry.insert("tool_name".into(), json!(name));
            report.entries.push(Value::Object(entry));
            report.total += 1;
        }
        Ok(report)
    }
}
