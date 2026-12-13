//! Normalization of the recorded and the actual output, and JSON string quoting.

/// Replaces the value after `marker` up to the next of `ends`.
fn mask(text: &str, marker: &str, ends: &[char], with: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        out.push_str(with);
        rest = &tail[tail.find(|c| ends.contains(&c)).unwrap_or(tail.len())..];
    }
    out.push_str(rest);
    out
}

/// Artifact ids as first-seen ordinals, so equal ids stay equal and different ones differ.
fn ordinal_ids(text: &str, seen: &mut Vec<String>) -> String {
    let marker = "\"artifact_id\": \"";
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        let stop = tail.find('"').unwrap_or(tail.len());
        let id = tail[..stop].to_owned();
        let position = seen
            .iter()
            .position(|known| *known == id)
            .unwrap_or_else(|| {
                seen.push(id);
                seen.len() - 1
            });
        out.push_str(&format!("<ID{position}>"));
        rest = &tail[stop..];
    }
    out.push_str(rest);
    out
}

/// The values after `marker`, each up to the next of `ends`.
fn values<'a>(text: &'a str, marker: &str, ends: &[char]) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let tail = &rest[at + marker.len()..];
        let stop = tail.find(|c| ends.contains(&c)).unwrap_or(tail.len());
        found.push(&tail[..stop]);
        rest = &tail[stop..];
    }
    found
}

/// `datetime.isoformat()` of a UTC time: seconds, an optional six-digit fraction, `+00:00`.
fn isoformat_shaped(value: &str) -> bool {
    let digits =
        |part: &str, count: usize| part.len() == count && part.bytes().all(|b| b.is_ascii_digit());
    let Some(body) = value.strip_suffix("+00:00") else {
        return false;
    };
    let (seconds, fraction) = match body.split_once('.') {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (body, None),
    };
    let Some((date, time)) = seconds.split_once('T') else {
        return false;
    };
    let date_ok = date.split('-').map(str::len).eq([4, 2, 2])
        && date.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let time_ok = time.split(':').map(str::len).eq([2, 2, 2])
        && time.bytes().all(|b| b.is_ascii_digit() || b == b':');
    date_ok && time_ok && fraction.is_none_or(|f| digits(f, 6) && f != "000000")
}

fn integer(value: &str, signed: bool) -> bool {
    let digits = if signed {
        value.strip_prefix('-').unwrap_or(value)
    } else {
        value
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
}

/// The fields that are masked must have the type and shape Python writes: a mismatch is a
/// failure, not something the mask hides.
fn validate(text: &str) {
    for value in values(text, "\"registered_at\": \"", &['"']) {
        assert!(
            isoformat_shaped(value),
            "registered_at is not isoformat: {value}"
        );
    }
    for key in ["device", "inode", "size"] {
        for value in values(text, &format!("\"{key}\": "), &[',', '}', '\n']) {
            assert!(
                integer(value, false),
                "{key} is not an unsigned integer: {value}"
            );
        }
    }
    for value in values(text, "\"mtime_ns\": ", &[',', '}', '\n']) {
        assert!(integer(value, true), "mtime_ns is not an integer: {value}");
    }
}

pub fn normalize(text: &str, seen: &mut Vec<String>) -> String {
    validate(text);
    let text = mask(text, "\"product_version\": \"", &['"'], "<VERSION>");
    let text = mask(&text, "\"registered_at\": \"", &['"'], "<TIME>");
    let text = ordinal_ids(&text, seen);
    ["device", "inode", "mtime_ns"]
        .iter()
        .fold(text, |text, key| {
            mask(&text, &format!("\"{key}\": "), &[',', '}', '\n'], "<N>")
        })
}

pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
