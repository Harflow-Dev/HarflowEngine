//! Python-compatible JSON rendering: `json.dumps(sort_keys=True)` with default separators, and
//! `repr(float)`. Evidence: HarflowMCP 3ce4b9d backends/normalize.py:40-48.
use serde_json::{Number, Value};

/// Python `repr(float)`: shortest round-trip digits, fixed notation for decimal exponents -4..=15.
pub fn py_float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x == 0.0 {
        return format!("{sign}0.0");
    }
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let body = if (-4..=15).contains(&exp) {
        if exp >= 0 {
            let at = exp as usize + 1;
            let whole = format!("{digits:0<at$}");
            let (int, frac) = whole.split_at(at);
            format!("{int}.{}", if frac.is_empty() { "0" } else { frac })
        } else {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let (head, rest) = digits.split_at(1);
        let rest = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let magnitude = exp.unsigned_abs();
        format!(
            "{head}{rest}e{}{magnitude:02}",
            if exp < 0 { '-' } else { '+' }
        )
    };
    format!("{sign}{body}")
}
/// A JSON number as Python's `json.dumps` writes it.
pub fn py_number(n: &Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    match n.as_f64() {
        Some(f) if f.is_nan() => "NaN".into(),
        Some(f) if f.is_infinite() => if f < 0.0 { "-Infinity" } else { "Infinity" }.into(),
        Some(f) => py_float_repr(f),
        None => n.to_string(),
    }
}
fn escape(text: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (ascii && (c as u32) >= 0x7f) => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
fn write(value: &Value, ascii: bool, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&py_number(n)),
        Value::String(s) => escape(s, ascii, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(item, ascii, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            out.push('{');
            for (i, (key, item)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                escape(key, ascii, out);
                out.push_str(": ");
                write(item, ascii, out);
            }
            out.push('}');
        }
    }
}
/// `json.dumps(value, sort_keys=True, ensure_ascii=ascii)`; keys sort by code point because the
/// map is ordered by UTF-8 bytes.
pub fn py_dumps(value: &Value, ascii: bool) -> String {
    let mut out = String::new();
    write(value, ascii, &mut out);
    out
}
/// Python `bool(value)`.
pub fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
/// Python `str(value)` for scalars; containers render as JSON (ledger P-P05B-9).
pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => py_number(n),
        other => py_dumps(other, false),
    }
}
