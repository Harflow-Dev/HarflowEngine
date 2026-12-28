use hf_domain::task_lifecycle::ExecutionObservation;
type Events = Vec<hf_storage::EventAppend>;
/// Retains an event within the capture bounds and records any omission.
pub(super) fn retain(
    next_seq: &mut u64,
    events: &mut Events,
    observation: &mut ExecutionObservation,
    event: hf_interfaces::task_runtime::NormalizedEvent,
    retention_full: &mut bool,
    projected_bytes: &mut u64,
) -> Result<(), super::Error> {
    observation.event_projection_truncated |= event.truncated;
    let bytes = event.body.len() as u64 + 1;
    if *retention_full
        || events.len() >= 64
        || observation
            .normalized_event_bytes
            .saturating_add(*projected_bytes)
            .saturating_add(bytes)
            > 64 * 1024 * 1024 - 131072
    {
        *retention_full = true;
        observation.omitted_events = observation
            .omitted_events
            .checked_add(1)
            .ok_or(super::Error::Refused)?;
        observation.observation_gap = true;
        observation.event_projection_truncated = true;
        return Ok(());
    }
    *projected_bytes += bytes;
    events.push(hf_storage::EventAppend {
        seq: *next_seq,
        kind: event.kind,
        raw_len: event.body.len() as u64,
        body: event.body,
    });
    *next_seq += 1;
    Ok(())
}
