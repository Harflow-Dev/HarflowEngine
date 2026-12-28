//! Exact immutable production invitation handoff, distinct from historical HFTW v1.
use super::WRITER_PAYLOAD_BYTES;
use super::declaration::decode_checked;
use super::invitation::{Reader, encode_optional};
use super::writer::{decode_writer_bootstrap_optional, encode_writer_bootstrap_optional};
use hf_application::{owner_runtime::DigestPort, task_runtime::InvalidIntent};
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
    encode_checked(None, v, payload)
}
/// As `encode_writer_bootstrap_prepared`, able to verify every declared configuration digest.
pub fn encode_writer_bootstrap_prepared_with(
    digest: &dyn DigestPort,
    v: &WriterBootstrap,
    payload: &[u8],
) -> Result<Vec<u8>, InvalidIntent> {
    encode_checked(Some(digest), v, payload)
}
fn encode_checked(
    digest: Option<&dyn DigestPort>,
    v: &WriterBootstrap,
    payload: &[u8],
) -> Result<Vec<u8>, InvalidIntent> {
    let decoded = decode_checked(digest, payload)?;
    if decoded.invitation != v.invitation {
        return Err(InvalidIntent);
    }
    replace(&encode_writer_bootstrap_optional(v)?, payload, 2)
}
pub fn decode_writer_bootstrap_prepared(
    bytes: &[u8],
) -> Result<(WriterBootstrap, Vec<u8>), InvalidIntent> {
    decode_prepared(None, bytes)
}
/// As `decode_writer_bootstrap_prepared`, able to verify every declared configuration digest.
pub fn decode_writer_bootstrap_prepared_with(
    digest: &dyn DigestPort,
    bytes: &[u8],
) -> Result<(WriterBootstrap, Vec<u8>), InvalidIntent> {
    decode_prepared(Some(digest), bytes)
}
fn decode_prepared(
    digest: Option<&dyn DigestPort>,
    bytes: &[u8],
) -> Result<(WriterBootstrap, Vec<u8>), InvalidIntent> {
    if bytes.len() > WRITER_PAYLOAD_BYTES || !bytes.starts_with(b"HFTW\x02") {
        return Err(InvalidIntent);
    }
    let (start, end) = invitation_span(bytes)?;
    let payload = bytes.get(start + 8..end).ok_or(InvalidIntent)?.to_vec();
    let decoded = decode_checked(digest, &payload)?;
    let legacy = replace(bytes, &encode_optional(&decoded.invitation)?, 1)?;
    let value = decode_writer_bootstrap_optional(&legacy)?;
    if encode_checked(digest, &value, &payload)? != bytes {
        return Err(InvalidIntent);
    }
    Ok((value, payload))
}
