//! Canonical bounded bytes for the private original-stream stop request.
use hf_application::task_runtime::InvalidIntent;
pub fn encode_stop_task(request_id: &str, task_id: &str) -> Result<Vec<u8>, InvalidIntent> {
    for value in [request_id, task_id] {
        if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
            return Err(InvalidIntent);
        }
    }
    let request = serde_json::to_string(request_id).map_err(|_| InvalidIntent)?;
    let task = serde_json::to_string(task_id).map_err(|_| InvalidIntent)?;
    let frame = format!("{{\"type\":\"control_request\",\"request_id\":{request},\"request\":{{\"subtype\":\"stop_task\",\"task_id\":{task}}}}}\n").into_bytes();
    if frame.len() > 512 {
        return Err(InvalidIntent);
    }
    Ok(frame)
}
