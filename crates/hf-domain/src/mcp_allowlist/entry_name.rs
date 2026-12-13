//! The `server/tool` grammar: `([A-Za-z0-9_-]+)/([A-Za-z0-9_.-]+|\*)`, ASCII only, whole text.

pub fn server_ok(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn tool_ok(text: &str) -> bool {
    text == "*"
        || (!text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || (b == b'_' || b == b'.' || b == b'-')))
}

/// Python's `_ENTRY.fullmatch`.
pub fn entry_ok(text: &str) -> bool {
    text.split_once('/')
        .is_some_and(|(server, tool)| server_ok(server) && tool_ok(tool))
}
