//! Digest-bound environment transfer; only complete immutable bytes are executable.
use super::{Error, io};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{environment::MAX_ENVIRONMENT_ENCODED_BYTES, ownership::Digest};
use hf_interfaces::task_runtime::{
    BlobChunk, BlobTransfer, CHUNK_BYTES, decode_chunk, decode_environment, encode_chunk,
    encode_environment,
};
use hf_platform::task_runtime::channel::Channel;
use std::time::{Duration, Instant};
pub struct EnvironmentSender {
    bytes: Vec<u8>,
    digest: Digest,
    at: usize,
}
impl EnvironmentSender {
    pub fn new(values: impl AsRef<[(String, String)]>) -> Result<Self, Error> {
        let bytes = encode_environment(values.as_ref()).map_err(|_| Error::Refused)?;
        let digest = hf_storage::Sha256Digest.digest_parts(&[&bytes]);
        Ok(Self {
            bytes,
            digest,
            at: 0,
        })
    }
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, Error> {
        if self.at == self.bytes.len() {
            return Ok(None);
        }
        let end = (self.at + CHUNK_BYTES).min(self.bytes.len());
        let chunk = BlobChunk {
            offset: self.at as u32,
            total: self.bytes.len() as u32,
            digest: self.digest.clone(),
            bytes: self.bytes[self.at..end].to_vec(),
        };
        let mut bytes = vec![2];
        bytes.extend(encode_chunk(&chunk).map_err(|_| Error::Refused)?);
        self.at = end;
        Ok(Some(io::frame(bytes)))
    }
}
/// The whole environment receive, measured from its first frame.
pub(super) const OVERALL_DEADLINE: Duration = Duration::from_secs(15);
pub fn receive_environment(
    channel: &mut Channel,
    expected: &Digest,
) -> Result<Vec<(String, String)>, Error> {
    receive_environment_within(channel, expected, OVERALL_DEADLINE)
}
/// Each receive waits until the earlier of the per-frame deadline and `overall` after the
/// first frame, so a slow sender cannot hold the owner for every frame's full deadline.
pub(super) fn receive_environment_within(
    channel: &mut Channel,
    expected: &Digest,
    overall: Duration,
) -> Result<Vec<(String, String)>, Error> {
    let mut transfer = None;
    let mut received = 0;
    let mut overall_deadline: Option<Instant> = None;
    loop {
        let frame_deadline = io::deadline();
        let deadline = overall_deadline.map_or(frame_deadline, |o| o.min(frame_deadline));
        let frame = io::receive(channel, deadline)?;
        // A frame completed after the overall deadline is late, however it arrived.
        within(overall_deadline)?;
        overall_deadline.get_or_insert_with(|| Instant::now() + overall);
        if frame.get(4) != Some(&2) {
            return Err(Error::Refused);
        }
        let chunk =
            decode_chunk(frame.get(5..).ok_or(Error::Refused)?).map_err(|_| Error::Refused)?;
        if &chunk.digest != expected || chunk.total as usize > MAX_ENVIRONMENT_ENCODED_BYTES {
            return Err(Error::Refused);
        }
        if transfer.is_none() {
            transfer = Some(
                BlobTransfer::new(chunk.total, expected.clone(), MAX_ENVIRONMENT_ENCODED_BYTES)
                    .map_err(|_| Error::Refused)?,
            );
        }
        transfer
            .as_mut()
            .ok_or(Error::Refused)?
            .push(&chunk)
            .map_err(|_| Error::Refused)?;
        received += chunk.bytes.len();
        if received == chunk.total as usize {
            break;
        }
    }
    within(overall_deadline)?;
    let (bytes, _) = transfer
        .ok_or(Error::Refused)?
        .finish()
        .map_err(|_| Error::Refused)?;
    if hf_storage::Sha256Digest.digest_parts(&[&bytes]) != *expected {
        return Err(Error::Refused);
    }
    let values = decode_environment(&bytes).map_err(|_| Error::Refused)?;
    within(overall_deadline)?;
    Ok(values)
}
/// Past the overall deadline the receive fails like any other timeout.
pub(super) fn within(deadline: Option<Instant>) -> Result<(), Error> {
    match deadline {
        Some(deadline) if Instant::now() >= deadline => Err(Error::Poisoned),
        _ => Ok(()),
    }
}
