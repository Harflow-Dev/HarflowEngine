//! Private experiment: sealed Statistics observations rendered without output side effects.
pub use super::feed_docs::StatsDoc;
use super::{feed_docs::item_value, py_exact::Exacts, py_float, read_errors, render};
use hf_application::ctl::task_reads::{ReadError, StatisticsObservation, StatsOut};
use serde_json::{Value, json};
use std::time::Instant;

pub const LINE_BYTES: usize = 256 * 1024;
pub const ITEM_FRAMES: usize = 200;
pub const FACTS: usize = 20_000;
const FRAME_FACTS: usize = 100;
const TOTAL_BYTES: usize = (ITEM_FRAMES + 2) * LINE_BYTES;

/// Fully staged, LF-terminated lines. Publish only after this result succeeds.
#[derive(Debug)]
pub struct StatisticsStream {
    lines: Vec<String>,
}

impl StatisticsStream {
    pub fn frames(&self) -> &[String] {
        &self.lines
    }

    pub fn into_frames(self) -> Vec<String> {
        self.lines
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatisticsStreamError {
    StreamLimit,
    Deadline,
    Encoding,
}

struct Staging {
    lines: Vec<String>,
    bytes: usize,
    deadline: Instant,
}

impl Staging {
    fn check(&self) -> Result<(), StatisticsStreamError> {
        if Instant::now() >= self.deadline {
            return Err(StatisticsStreamError::Deadline);
        }
        Ok(())
    }

    fn push(&mut self, line: String) -> Result<(), StatisticsStreamError> {
        self.check()?;
        if line.len() > LINE_BYTES || self.bytes + line.len() > TOTAL_BYTES {
            return Err(StatisticsStreamError::StreamLimit);
        }
        self.bytes += line.len();
        self.lines.push(line);
        Ok(())
    }
}

fn frame(kind: &str, sequence: usize, payload: Value) -> Value {
    let mut value = render::stamp("harflow.statistics-stream", payload);
    value["kind"] = json!(kind);
    value["sequence"] = json!(sequence);
    value
}

/// Render a standalone refusal without attaching history or state-root data.
pub fn render_read_error(error: &ReadError, root: &str) -> String {
    let error = read_errors::describe(error, read_errors::ReadPath::Statistics, root);
    let message: String = error.message.chars().take(512).collect();
    py_float::line(&frame(
        "error",
        0,
        json!({"error": {"code": error.code, "message": message}}),
    ))
}

/// Render a standalone refusal for failed preparation of the framed result.
pub fn render_frame_error(error: StatisticsStreamError) -> String {
    let (code, message) = match error {
        StatisticsStreamError::StreamLimit => {
            ("stream_limit", "Statistics exceed the bounded stream")
        }
        StatisticsStreamError::Deadline => (
            "discovery_budget",
            "Statistics foreground deadline exhausted",
        ),
        StatisticsStreamError::Encoding => {
            ("internal_error", "Statistics stream could not be encoded")
        }
    };
    py_float::line(&frame(
        "error",
        0,
        json!({"error": {"code": code, "message": message}}),
    ))
}

fn metadata(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        for key in ["items", "next_cursor", "has_more"] {
            map.remove(key);
        }
    }
    value
}

fn metadata_line(kind: &str, doc: &StatsDoc<'_>, value: Value) -> String {
    py_float::line_with(
        &frame(kind, 0, json!({"metadata": metadata(value)})),
        &Exacts::from(doc.exact("/metadata/retention/days")),
    )
}

fn items_prefix(generation: &str, sequence: usize) -> Result<String, StatisticsStreamError> {
    let value = frame(
        "items",
        sequence,
        json!({
            "generation": generation, "snapshot_id": generation,
        }),
    );
    let mut prefix = serde_json::to_string(&value).map_err(|_| StatisticsStreamError::Encoding)?;
    prefix.pop();
    prefix.push_str(",\"items\":[");
    Ok(prefix)
}

fn append_items(
    staged: &mut Staging,
    generation: &str,
    items: &[hf_domain::ctl::statistics::StatItem],
) -> Result<usize, StatisticsStreamError> {
    let mut prefix = items_prefix(generation, 1)?;
    let mut count = 0;
    let mut frames = 0;
    for item in items {
        staged.check()?;
        let encoded = serde_json::to_string(&item_value(item))
            .map_err(|_| StatisticsStreamError::Encoding)?;
        staged.check()?;
        if count == FRAME_FACTS
            || prefix.len() + usize::from(count > 0) + encoded.len() + 3 > LINE_BYTES
        {
            if count == 0 {
                return Err(StatisticsStreamError::StreamLimit);
            }
            prefix.push_str("]}\n");
            staged.push(prefix)?;
            frames += 1;
            prefix = items_prefix(generation, frames + 1)?;
            count = 0;
        }
        if frames >= ITEM_FRAMES || prefix.len() + encoded.len() + 3 > LINE_BYTES {
            return Err(StatisticsStreamError::StreamLimit);
        }
        if count > 0 {
            prefix.push(',');
        }
        prefix.push_str(&encoded);
        count += 1;
    }
    if count > 0 {
        prefix.push_str("]}\n");
        staged.push(prefix)?;
        frames += 1;
    }
    Ok(frames)
}

/// Render an already sealed observation. Storage resources must be released by the caller.
/// The absolute deadline can be shared with acquisition to bound the complete operation.
pub fn render_statistics_stream(
    observation: StatisticsObservation,
    doc: &StatsDoc<'_>,
    deadline: Instant,
) -> Result<StatisticsStream, StatisticsStreamError> {
    let mut staged = Staging {
        lines: Vec::new(),
        bytes: 0,
        deadline,
    };
    staged.check()?;
    match observation {
        StatisticsObservation::Ready { meta, items } => {
            if items.len() > FACTS {
                return Err(StatisticsStreamError::StreamLimit);
            }
            staged.push(metadata_line("begin", doc, doc.ready(&meta, &[], None)))?;
            let frames = append_items(&mut staged, &meta.generation, &items)?;
            let complete = frame(
                "complete",
                frames + 1,
                json!({
                    "generation": meta.generation, "snapshot_id": meta.generation,
                    "item_count": items.len(), "item_frame_count": frames,
                }),
            );
            staged.push(py_float::line(&complete))?;
        }
        StatisticsObservation::Unavailable(diagnostics) => {
            let value = doc.result(&StatsOut::Unavailable(diagnostics), doc.now);
            staged.push(metadata_line("unavailable", doc, value))?;
        }
        StatisticsObservation::Preparing(diagnostics) => {
            let value = doc.result(&StatsOut::Preparing(diagnostics), doc.now);
            staged.push(metadata_line("preparing", doc, value))?;
        }
    }
    staged.check()?;
    Ok(StatisticsStream {
        lines: staged.lines,
    })
}
