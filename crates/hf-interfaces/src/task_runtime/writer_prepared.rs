//! Exact immutable production invitation handoff, distinct from historical HFTW v1.
use super::invitation::{Reader, encode_invitation};
use super::{
    WRITER_PAYLOAD_BYTES, decode_production_invitation, decode_writer_bootstrap,
    encode_writer_bootstrap,
};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::task_runtime::WriterBootstrap;
fn invitation_span(bytes: &[u8]) -> Result<(usize, usize), InvalidIntent> {
    let mut reader = Reader { bytes, at: 5 };
    reader.text()?;
    let start = reader.at;
    let size = usize::try_from(reader.number()?).map_err(|_| InvalidIntent)?;
    reader.take(size)?;
    Ok((start, reader.at))
}
fn replace(bytes: &[u8], payload: &[u8], version: u8) -> Result<Vec<u8>, InvalidIntent> {
    let (start, end) = invitation_span(bytes)?;
    let mut out = bytes[..start].to_vec();
    out[4] = version;
    out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(&bytes[end..]);
    if out.len() > WRITER_PAYLOAD_BYTES {
        return Err(InvalidIntent);
    }
    Ok(out)
}
pub fn encode_writer_bootstrap_prepared(
    v: &WriterBootstrap,
    payload: &[u8],
) -> Result<Vec<u8>, InvalidIntent> {
    let decoded = decode_production_invitation(payload)?;
    if decoded.invitation != v.invitation {
        return Err(InvalidIntent);
    }
    replace(&encode_writer_bootstrap(v)?, payload, 2)
}
pub fn decode_writer_bootstrap_prepared(
    bytes: &[u8],
) -> Result<(WriterBootstrap, Vec<u8>), InvalidIntent> {
    if bytes.len() > WRITER_PAYLOAD_BYTES || !bytes.starts_with(b"HFTW\x02") {
        return Err(InvalidIntent);
    }
    let (start, end) = invitation_span(bytes)?;
    let payload = bytes.get(start + 8..end).ok_or(InvalidIntent)?.to_vec();
    let decoded = decode_production_invitation(&payload)?;
    let legacy = replace(bytes, &encode_invitation(&decoded.invitation)?, 1)?;
    let value = decode_writer_bootstrap(&legacy)?;
    if encode_writer_bootstrap_prepared(&value, &payload)? != bytes {
        return Err(InvalidIntent);
    }
    Ok((value, payload))
}
