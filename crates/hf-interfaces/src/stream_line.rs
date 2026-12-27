use hf_domain::text::py_is_whitespace;
use serde_json::Value;

/// HarflowMCP 3ce4b9d tasks.py:224.
pub(crate) const STREAM_LINE_LIMIT: usize = 8 << 20;
pub(crate) const STREAM_IDENTIFIER_BYTES: usize = 4096;

pub(crate) enum Line {
    Blank,
    Unparsable,
    /// Object text the parser refused, or an array nested past its limit.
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
        Err(error) if rejected_container(line, &error) => Line::RejectedContainer,
        _ => Line::Unparsable,
    }
}

/// Text such as `[warn] retrying` is not a container: an array counts only when it nests past the
/// parser's limit. `serde_json` reports that limit in the message alone.
fn rejected_container(line: &str, error: &serde_json::Error) -> bool {
    line.starts_with('{')
        || line.starts_with('[') && error.to_string().starts_with("recursion limit exceeded")
}

pub(crate) fn valid_string(s: &str, max_bytes: usize) -> bool {
    !s.is_empty() && s.len() <= max_bytes && !s.chars().any(char::is_control)
}

pub(crate) fn chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
