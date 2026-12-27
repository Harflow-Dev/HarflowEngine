//! One line of a backend JSON stream: bounds, decoding and the object check.
//! Evidence: HarflowMCP 3ce4b9d stream.py (`parse_line`), tasks.py:5228-5314.
use hf_domain::text::py_is_whitespace;
use serde_json::Value;

/// HarflowMCP 3ce4b9d tasks.py:224.
pub(crate) const STREAM_LINE_LIMIT: usize = 8 << 20;
pub(crate) const STREAM_IDENTIFIER_BYTES: usize = 4096;

/// Below the shallowest nesting at which Python was measured to raise (995 levels on 3.9.6; 3.11 to
/// 3.14 parse 900).
const ARRAY_OPENERS: usize = 512;

pub(crate) enum Line {
    Blank,
    Unparsable,
    /// Object text the parser refused, or refused `[` text with at least `ARRAY_OPENERS` openers.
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

/// Python skips broken or log text that starts with `[`, but raises on very deep arrays. The opener
/// count bounds the depth, whichever error the parser met first.
fn rejected_container(line: &str) -> bool {
    line.starts_with('{')
        || line.starts_with('[')
            && line.bytes().filter(|b| matches!(b, b'[' | b'{')).count() >= ARRAY_OPENERS
}

pub(crate) fn valid_string(s: &str, max_bytes: usize) -> bool {
    !s.is_empty() && s.len() <= max_bytes && !s.chars().any(char::is_control)
}

pub(crate) fn chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
