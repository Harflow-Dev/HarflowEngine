//! One line of a backend JSON stream: bounds, decoding and the object check.
//! Evidence: HarflowMCP 3ce4b9d stream.py (`parse_line`), tasks.py:5228-5314.
use hf_domain::text::py_is_whitespace;
use serde_json::Value;

/// HarflowMCP 3ce4b9d tasks.py:224.
pub(crate) const STREAM_LINE_LIMIT: usize = 8 << 20;
pub(crate) const STREAM_IDENTIFIER_BYTES: usize = 4096;

/// `serde_json` refuses this many nested containers.
const NESTING_LIMIT: usize = 128;

pub(crate) enum Line {
    Blank,
    Unparsable,
    /// Object text the parser refused, or an array that may nest past its limit.
    RejectedContainer,
    Object(Value),
}

pub(crate) fn parse(bytes: &[u8]) -> Line {
    if bytes.len() > STREAM_LINE_LIMIT {
        return Line::Unparsable;
    }
    let text = String::from_utf8_lossy(bytes);
    let line = text.trim_matches(py_is_whitespace);
    if line.is_empty() {
        return Line::Blank;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(value @ Value::Object(_)) => Line::Object(value),
        Err(_) if rejected_container(line) => Line::RejectedContainer,
        _ => Line::Unparsable,
    }
}

/// Text such as `[warn] retrying` is skippable. Array text counts only with enough openers to reach
/// the nesting limit, whichever error the parser met first; openers inside strings count too.
fn rejected_container(line: &str) -> bool {
    line.starts_with('{')
        || line.starts_with('[')
            && line.bytes().filter(|b| matches!(b, b'[' | b'{')).count() >= NESTING_LIMIT
}

pub(crate) fn valid_string(s: &str, max_bytes: usize) -> bool {
    !s.is_empty() && s.len() <= max_bytes && !s.chars().any(char::is_control)
}

pub(crate) fn chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
