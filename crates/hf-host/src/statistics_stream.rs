//! Internal composition of an authorized observation and deadline-bound pipe output.
use hf_application::ctl::task_reads::{
    Reads, SESSION_MARGIN, STATISTICS_BUDGET, StatisticsObservation, statistics_observation,
};
use hf_domain::ctl::{
    state_root::StateRoot,
    statistics_time::{Bounds, Retention},
};
use hf_interfaces::ctl::statistics_stream::{
    StatsDoc, render_frame_error, render_read_error, render_statistics_stream,
};
use hf_platform::ctl::bounded_output::write_frames;
use std::{
    io,
    os::fd::AsFd,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A complete transport result, after writing all frames. Refusals require a failed exit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Sent,
    Refused,
}

/// Stage an observation under the ordinary gate, then write to a dedicated pipe.
/// A write error may leave a provisional prefix. The caller must exit unsuccessfully.
pub fn write_statistics_stream(
    reads: &Reads<'_>,
    root: &StateRoot,
    bounds: Option<Bounds>,
    retention: Retention,
    pipe: &impl AsFd,
    output_budget: Duration,
) -> io::Result<Outcome> {
    let now = Instant::now();
    let cap = reads
        .deadline
        .checked_sub(SESSION_MARGIN)
        .unwrap_or(reads.deadline);
    let capture_by = (now + STATISTICS_BUDGET).min(cap);
    let mut doc = StatsDoc {
        root: root.as_str(),
        bounds,
        now: None,
        retention,
    };
    let outcome = statistics_observation(
        reads,
        root,
        bounds,
        &doc,
        capture_by.saturating_duration_since(Instant::now()),
    );
    let (frames, outcome) = match outcome {
        Ok(observation) => {
            doc.now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| i64::try_from(elapsed.as_micros()).ok());
            let render_by = if matches!(observation, StatisticsObservation::Ready { .. }) {
                capture_by
            } else {
                reads.deadline
            };
            match render_statistics_stream(observation, &doc, render_by) {
                Ok(stream) => (stream.into_frames(), Outcome::Sent),
                Err(error) => (vec![render_frame_error(error)], Outcome::Refused),
            }
        }
        Err(error) => (
            vec![render_read_error(&error, root.as_str())],
            Outcome::Refused,
        ),
    };
    let output_by = Instant::now()
        .checked_add(output_budget)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid output budget"))?;
    write_frames(pipe, &frames, output_by)?;
    Ok(outcome)
}
