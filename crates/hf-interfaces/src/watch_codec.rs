//! Bounded opaque cursor mapping after caller/root qualification by application ports.
use base64::{
    Engine,
    alphabet::STANDARD as STANDARD_ALPHABET,
    engine::{
        DecodePaddingMode,
        general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE},
    },
};
use hf_application::task_watch::{WatchCodecPort, WatchError};
use hf_domain::task_watch::WatchCursor;
use serde_json::{Value, json};

/// Padded standard alphabet. Python's `b64decode(altchars=b"-_", validate=True)` maps `-_` to
/// `+/` and then accepts the standard alphabet, so a cursor may mix both and must be padded;
/// nonzero trailing bits are tolerated.
const PADDED: GeneralPurpose = GeneralPurpose::new(
    &STANDARD_ALPHABET,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

fn decode_base64(raw: &str) -> Result<Vec<u8>, WatchError> {
    let translated: Vec<u8> = raw
        .bytes()
        .map(|byte| match byte {
            b'-' => b'+',
            b'_' => b'/',
            other => other,
        })
        .collect();
    PADDED
        .decode(translated)
        .map_err(|_| WatchError::InvalidCursor)
}

pub struct WatchJsonCodec;
impl WatchCodecPort for WatchJsonCodec {
    fn decode(&self, raw: &str, expected_root: &str) -> Result<WatchCursor, WatchError> {
        if raw.is_empty() || raw.len() > 2048 {
            return Err(WatchError::InvalidCursor);
        }
        let bytes = decode_base64(raw)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| WatchError::InvalidCursor)?;
        if value.get("v").and_then(Value::as_u64) != Some(1)
            || value.get("scope").and_then(Value::as_str) != Some("task-list-watch.v1")
        {
            return Err(WatchError::InvalidCursor);
        }
        let cursor = WatchCursor {
            root: value
                .get("root")
                .and_then(Value::as_str)
                .ok_or(WatchError::InvalidCursor)?
                .into(),
            epoch: value
                .get("epoch")
                .and_then(Value::as_str)
                .ok_or(WatchError::InvalidCursor)?
                .into(),
            revision: value
                .get("revision")
                .and_then(Value::as_i64)
                .ok_or(WatchError::InvalidCursor)?,
        };
        if !cursor.validate() || cursor.root != expected_root {
            return Err(WatchError::InvalidCursor);
        }
        Ok(cursor)
    }
    fn encode(&self, cursor: &WatchCursor) -> Result<String, WatchError> {
        if !cursor.validate() {
            return Err(WatchError::InvalidCursor);
        }
        let bytes = serde_json::to_vec(&json!({"v":1,"scope":"task-list-watch.v1",
            "root":cursor.root,"epoch":cursor.epoch,"revision":cursor.revision}))
        .map_err(|_| WatchError::InvalidCursor)?;
        Ok(URL_SAFE.encode(bytes))
    }
}
