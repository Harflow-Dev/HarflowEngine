//! Transactional, byte-bounded tool context and classification witnesses.
use super::{
    bounded::{EvidenceMap, ID_BYTES, head, size},
    denials::DenialEvidence,
};
use serde_json::{Map, Value, json};

const TOOL_BYTES: usize = 1024 * 1024;
const TEXT_BYTES: usize = 1024 * 1024;
const WITNESS_BYTES: usize = 64 * 1024;
const CONTEXT_BYTES: usize = 8192;
#[derive(Default)]
pub(super) struct Evidence {
    tools: EvidenceMap<(Value, Value)>,
    texts: EvidenceMap<String>,
    witnesses: EvidenceMap<()>,
}
impl Evidence {
    pub(super) fn commit(&mut self) {
        self.tools.commit();
        self.texts.commit();
        self.witnesses.commit();
    }
    pub(super) fn rollback(&mut self) {
        self.tools.rollback();
        self.texts.rollback();
        self.witnesses.rollback();
    }
    pub(super) fn tool(&self, id: &str) -> Option<&(Value, Value)> {
        self.tools.get(id)
    }
    pub(super) fn observe_tool(&mut self, id: &str, name: &Value, input: &Value) {
        if id.len() > ID_BYTES {
            return;
        }
        self.texts.invalidate(id);
        let name = name
            .as_str()
            .map(|n| Value::String(head(n, 256).to_owned()))
            .unwrap_or(Value::Null);
        let input = if size(input, CONTEXT_BYTES).is_some() {
            input.clone()
        } else {
            compact(input)
        };
        let payload = (size(&input, CONTEXT_BYTES + 1024).unwrap_or(CONTEXT_BYTES + 1024)
            + size(&name, 2048).unwrap_or(2048))
            * 2;
        self.tools
            .insert(id, (name, input), payload, 65536, TOOL_BYTES);
    }
    pub(super) fn invalidate_text(&mut self, id: &str) {
        if id.len() <= ID_BYTES {
            self.texts.invalidate(id);
        }
    }
    pub(super) fn observe_text(&mut self, id: &str, text: &str) {
        // Partial refusal texts must never satisfy exact measured matchers.
        if text.len() > 4 * 4096 || text.chars().take(4097).count() > 4096 {
            self.texts.invalidate(id);
            return;
        }
        self.texts
            .insert(id, text.to_owned(), text.len() * 2, 256, TEXT_BYTES);
    }
    pub(super) fn witness(&mut self, id: &str) -> bool {
        self.witnesses.insert(id, (), 0, 256, WITNESS_BYTES)
    }
    pub(super) fn witness_ids(&self) -> Vec<String> {
        self.witnesses.iter().map(|(id, ())| id.clone()).collect()
    }
    /// Classification is explicitly requested and bounded; ingestion never copies committed maps.
    pub(super) fn snapshot(&self, version: Option<String>) -> DenialEvidence {
        DenialEvidence {
            tool_inputs: self
                .tools
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            error_text: self
                .texts
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            result_ids: self.witnesses.iter().map(|(k, ())| k.clone()).collect(),
            version,
        }
    }
}
fn compact(input: &Value) -> Value {
    let mut out = Map::new();
    out.insert("__harflow_incomplete".into(), json!(true));
    for key in ["command", "file_path", "notebook_path", "path"] {
        if let Some(text) = input[key].as_str() {
            out.insert(key.into(), Value::String(head(text, 1024).to_owned()));
        }
    }
    Value::Object(out)
}
