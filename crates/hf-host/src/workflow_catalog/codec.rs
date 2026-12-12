//! The production definition codec: canonical bytes hashed with SHA-256.
use hf_application::workflow::ports::DefinitionCodec;
use hf_domain::workflow::json::{Json, JsonObject};
use hf_interfaces::workflow::json_render::{ascii_dumps_len, canonical_bytes};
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
