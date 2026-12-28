//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
use crate::py_json::py_dumps;
use hf_application::task_launch::LiveInputCodecPort;
use hf_domain::{task_launch::LaunchRefusal, text::py_is_blank};
use serde_json::json;

pub struct AntigravityLineCodec;

impl LiveInputCodecPort for AntigravityLineCodec {
    fn encode_user_line(&self, prompt: &str) -> Result<Vec<u8>, LaunchRefusal> {
        if py_is_blank(prompt) {
            return Err(LaunchRefusal::InvalidPrompt);
        }
        let mut line = py_dumps(
            &json!({"event": "user", "message": {"content": prompt}}),
            false,
        );
        line.push('\n');
        Ok(line.into_bytes())
    }
}
