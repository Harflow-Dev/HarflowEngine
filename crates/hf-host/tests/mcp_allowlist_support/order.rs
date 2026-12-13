//! Python writes members in insertion order and the engine in sorted order (parity row P28D-2).
//! This reorders the members of every object in a recorded JSON line by key, keeping the
//! bytes of each key and value, so the two spellings compare equal exactly when only the order
//! differs.

fn skip_space(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

fn string_end(text: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while text[at] != b'"' {
        at += if text[at] == b'\\' { 2 } else { 1 };
    }
    at + 1
}

/// The end of the value starting at `start`, and its text with object members sorted.
fn value(text: &[u8], start: usize) -> (usize, String) {
    match text[start] {
        b'{' => object(text, start),
        b'[' => array(text, start),
        b'"' => {
            let end = string_end(text, start);
            (end, String::from_utf8(text[start..end].to_vec()).unwrap())
        }
        _ => {
            let mut end = start;
            while end < text.len() && !matches!(text[end], b',' | b'}' | b']') {
                end += 1;
            }
            (end, String::from_utf8(text[start..end].to_vec()).unwrap())
        }
    }
}

fn array(text: &[u8], start: usize) -> (usize, String) {
    let mut items = Vec::new();
    let mut at = skip_space(text, start + 1);
    while text[at] != b']' {
        let (end, item) = value(text, at);
        items.push(item);
        at = skip_space(text, end);
        if text[at] == b',' {
            at = skip_space(text, at + 1);
        }
    }
    (at + 1, format!("[{}]", items.join(", ")))
}

fn object(text: &[u8], start: usize) -> (usize, String) {
    let mut members: Vec<(String, String)> = Vec::new();
    let mut at = skip_space(text, start + 1);
    while text[at] != b'}' {
        let key_end = string_end(text, at);
        let key = String::from_utf8(text[at..key_end].to_vec()).unwrap();
        at = skip_space(text, key_end);
        at = skip_space(text, at + 1);
        let (end, item) = value(text, at);
        members.push((key, item));
        at = skip_space(text, end);
        if text[at] == b',' {
            at = skip_space(text, at + 1);
        }
    }
    members.sort();
    let body: Vec<String> = members.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    (at + 1, format!("{{{}}}", body.join(", ")))
}

/// `text` with the members of every JSON-object line sorted by key; other lines are kept.
pub fn sorted_lines(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches('\n');
            if body.starts_with('{') && body.ends_with('}') {
                let (_, sorted) = object(body.as_bytes(), 0);
                format!("{sorted}{}", &line[body.len()..])
            } else {
                line.to_owned()
            }
        })
        .collect()
}
