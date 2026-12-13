//! Bounded explicit provider environment; the same-release owner/writer themselves start empty.
use super::invitation::{Reader, number};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::environment::{
    MAX_ENVIRONMENT_ENCODED_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_ENVIRONMENT_KEY_BYTES,
    MAX_ENVIRONMENT_RECORD_BYTES, environment_fits,
};
use std::collections::HashSet;
const MAGIC: &[u8] = b"HFTE\x01";
pub fn encode_environment(values: &[(String, String)]) -> Result<Vec<u8>, InvalidIntent> {
    environment_fits(values.iter().map(|(k, v)| (k.len(), v.len()))).map_err(|_| InvalidIntent)?;
    let mut out = MAGIC.to_vec();
    number(&mut out, values.len() as u64);
    let mut keys = HashSet::with_capacity(values.len());
    for (key, value) in values {
        if key.is_empty() || key.contains('=') || !keys.insert(key.as_str()) {
            return Err(InvalidIntent);
        }
        write_string(&mut out, key, MAX_ENVIRONMENT_KEY_BYTES)?;
        write_string(&mut out, value, MAX_ENVIRONMENT_RECORD_BYTES)?;
    }
    if out.len() > MAX_ENVIRONMENT_ENCODED_BYTES {
        return Err(InvalidIntent);
    }
    Ok(out)
}
pub fn decode_environment(bytes: &[u8]) -> Result<Vec<(String, String)>, InvalidIntent> {
    if bytes.len() > MAX_ENVIRONMENT_ENCODED_BYTES {
        return Err(InvalidIntent);
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(MAGIC.len())? != MAGIC {
        return Err(InvalidIntent);
    }
    let count = usize::try_from(r.number()?).map_err(|_| InvalidIntent)?;
    if count > MAX_ENVIRONMENT_ENTRIES {
        return Err(InvalidIntent);
    }
    let mut values = Vec::new();
    for _ in 0..count {
        let key = read_string(&mut r, MAX_ENVIRONMENT_KEY_BYTES)?;
        let value = read_string(&mut r, MAX_ENVIRONMENT_RECORD_BYTES)?;
        values.push((key, value));
    }
    if r.at != bytes.len() || encode_environment(&values)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(values)
}
fn write_string(out: &mut Vec<u8>, v: &str, limit: usize) -> Result<(), InvalidIntent> {
    if v.len() > limit || v.contains('\0') {
        return Err(InvalidIntent);
    }
    out.extend_from_slice(
        &u32::try_from(v.len())
            .map_err(|_| InvalidIntent)?
            .to_be_bytes(),
    );
    out.extend_from_slice(v.as_bytes());
    Ok(())
}
fn read_string(r: &mut Reader<'_>, limit: usize) -> Result<String, InvalidIntent> {
    let len = u32::from_be_bytes(r.take(4)?.try_into().map_err(|_| InvalidIntent)?);
    let len = usize::try_from(len).map_err(|_| InvalidIntent)?;
    if len > limit {
        return Err(InvalidIntent);
    }
    let result = std::str::from_utf8(r.take(len)?).map_err(|_| InvalidIntent)?;
    if result.contains('\0') {
        return Err(InvalidIntent);
    }
    Ok(result.to_owned())
}
