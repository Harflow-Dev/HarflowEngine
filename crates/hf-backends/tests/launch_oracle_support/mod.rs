//! Decoders for Python launch oracle fixtures.

fn hex_bytes(field: &str) -> Vec<u8> {
    assert_eq!(field.len() % 2, 0);
    (0..field.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&field[i..i + 2], 16).unwrap())
        .collect()
}

pub fn hex_text(field: &str) -> String {
    String::from_utf8(hex_bytes(field)).unwrap()
}

pub fn optional_hex(field: &str) -> Option<String> {
    (field != "-").then(|| hex_text(field))
}

pub fn network(field: &str) -> Option<bool> {
    (field != "-").then(|| field.parse().unwrap())
}

pub fn prompt(field: &str) -> String {
    let parts: Vec<_> = field.split(':').collect();
    match parts.as_slice() {
        ["h", hex] => hex_text(hex),
        ["r", lead, unit, count, tail] => {
            hex_text(lead) + &hex_text(unit).repeat(count.parse().unwrap()) + &hex_text(tail)
        }
        _ => panic!("unexpected prompt field {field}"),
    }
}

pub fn args(field: &str, text: &str) -> Vec<String> {
    if field.is_empty() {
        return Vec::new();
    }
    field
        .split(',')
        .map(|token| {
            token
                .strip_suffix('@')
                .map_or_else(|| hex_text(token), |prefix| hex_text(prefix) + text)
        })
        .collect()
}

pub fn initial(field: &str, text: &str) -> Option<Vec<u8>> {
    match field {
        "-" => None,
        "@" => Some(text.as_bytes().to_vec()),
        _ => Some(hex_bytes(field.strip_prefix("h:").unwrap())),
    }
}

pub fn env(field: &str) -> Vec<(String, String)> {
    if field == "-" {
        return Vec::new();
    }
    field
        .split(',')
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap();
            (hex_text(key), hex_text(value))
        })
        .collect()
}

pub fn hex_list(field: &str) -> Vec<String> {
    if field == "-" {
        return Vec::new();
    }
    field.split(',').map(hex_text).collect()
}
