//! Initial live-input launch intent in the existing v1 event format.
use hf_application::task_runtime::{InitialUserMessage, InvalidIntent};
use hf_domain::task_read::TaskId;
use serde_json::json;

pub fn initial_user_message(
    task: &TaskId,
    prompt: &str,
    at: &str,
) -> Result<InitialUserMessage, InvalidIntent> {
    let value = json!({
        "product": "harflow", "format": "harflow.event", "v": 1,
        "product_version": hf_domain::ctl::identity::PRODUCT_VERSION,
        "seq": 1, "kind": "user_message", "observed_at": at,
        "source_ts": null, "raw_offset": null, "task_id": task.as_str(),
        "text": prompt, "source": "initial"
    });
    let (body, truncated) = super::event_bounds::bounded(value)?;
    Ok(InitialUserMessage { body, truncated })
}
