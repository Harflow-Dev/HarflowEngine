//! JSON text as Python's `json.dumps(value, indent=2)` writes it: members in insertion order,
//! `ensure_ascii`, and a newline after the document.

#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Null,
    Bool(bool),
    Int(i64),
    Text(String),
    Array(Vec<Out>),
    Object(Vec<(&'static str, Out)>),
}

impl Out {
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    pub fn opt_text(value: Option<&str>) -> Self {
        value.map_or(Self::Null, Self::text)
    }

    pub fn opt_bool(value: Option<bool>) -> Self {
        value.map_or(Self::Null, Self::Bool)
    }
}

fn quoted(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn write(value: &Out, depth: usize, out: &mut String) {
    let inner = "  ".repeat(depth + 1);
    match value {
        Out::Null => out.push_str("null"),
        Out::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Out::Int(number) => out.push_str(&number.to_string()),
        Out::Text(text) => quoted(text, out),
        Out::Array(items) if items.is_empty() => out.push_str("[]"),
        Out::Object(members) if members.is_empty() => out.push_str("{}"),
        Out::Array(items) => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                out.push_str(&inner);
                write(item, depth + 1, out);
                out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&format!("{}]", "  ".repeat(depth)));
        }
        Out::Object(members) => {
            out.push_str("{\n");
            for (index, (key, item)) in members.iter().enumerate() {
                out.push_str(&inner);
                quoted(key, out);
                out.push_str(": ");
                write(item, depth + 1, out);
                out.push_str(if index + 1 < members.len() {
                    ",\n"
                } else {
                    "\n"
                });
            }
            out.push_str(&format!("{}}}", "  ".repeat(depth)));
        }
    }
}

/// The document with a trailing newline, as `print(json.dumps(document, indent=2))` writes it.
pub fn document(value: &Out) -> String {
    let mut out = String::new();
    write(value, 0, &mut out);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn nested_layout_matches_python_indent() {
        let value = Out::Object(vec![
            ("a", Out::Array(vec![])),
            ("b", Out::Array(vec![Out::text("x"), Out::Null])),
            (
                "c",
                Out::Object(vec![("d", Out::Bool(true)), ("e", Out::Int(1))]),
            ),
        ]);
        let want = "{\n  \"a\": [],\n  \"b\": [\n    \"x\",\n    null\n  ],\n  \"c\": {\n    \"d\": true,\n    \"e\": 1\n  }\n}\n";
        assert_eq!(document(&value), want);
    }

    #[test]
    fn text_is_ascii_escaped_with_surrogate_pairs() {
        let mut out = String::new();
        quoted("a\"\\\n\t\u{1}\u{7f}é😀", &mut out);
        assert_eq!(
            out,
            "\"a\\\"\\\\\\n\\t\\u0001\\u007f\\u00e9\\ud83d\\ude00\""
        );
    }
}
