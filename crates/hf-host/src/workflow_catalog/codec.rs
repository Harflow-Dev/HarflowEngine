//! The production definition codec: canonical bytes hashed with SHA-256.
use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::ports::RunCodec;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_interfaces::workflow::json_render::{
    Style, ascii_dumps_len, canonical_bytes, render_object,
};
use hf_storage::Sha256Stream;

#[derive(Clone, Copy, Debug, Default)]
pub struct HostCodec;

impl DefinitionCodec for HostCodec {
    fn sha256_hex(&self, bytes: &[u8]) -> String {
        // The stream's own ceiling bounds every input a definition can produce.
        let Ok(mut stream) = Sha256Stream::with_limit(512 * 1024 * 1024) else {
            return String::new();
        };
        if stream.update(bytes).is_err() {
            return String::new();
        }
        stream
            .finish()
            .map(|digest| digest.as_str().to_string())
            .unwrap_or_default()
    }

    fn definition_sha256(&self, definition: &JsonObject) -> String {
        self.sha256_hex(&canonical_bytes(definition))
    }

    fn ascii_dumps_len(&self, value: &Json) -> usize {
        ascii_dumps_len(value)
    }
}

impl RunCodec for HostCodec {
    fn candidate_key(&self, candidate: &JsonObject) -> String {
        let mut signature = JsonObject::new();
        for key in ["backend", "model", "reasoning_effort", "max_turns"] {
            signature.insert(key, candidate.get(key).cloned().unwrap_or(Json::Null));
        }
        for key in [
            "conversation_profile",
            "group_report_output",
            "git_https_rewrite",
            "observe_repos",
        ] {
            if let Some(value) = candidate.get(key) {
                signature.insert(key, value.clone());
            }
        }
        for key in ["caller_approvals", "caller_write_approvals"] {
            if candidate.get(key) == Some(&Json::Bool(true)) {
                signature.insert(key, Json::Bool(true));
            }
        }
        if let Some(Json::Array(commands)) = candidate.get("allowed_commands")
            && !commands.is_empty()
        {
            signature.insert("allowed_commands", Json::Array(commands.clone()));
        }
        render_object(&signature, Style::SortedLine)
    }
}
