use super::{compact_rows, output::*};

pub(super) fn usage_recovery(recovery: &JsonObject) -> Json {
    let choices = nodes(recovery, "choices")
        .take(20)
        .map(|row| {
            let candidate = map(row, "candidate");
            let bounded = JsonObject::from_entries(
                candidate
                    .iter()
                    .filter(|(k, _)| {
                        ["backend", "model", "reasoning_effort", "max_turns"].contains(k)
                    })
                    .map(|(k, v)| {
                        (
                            k.to_string(),
                            if v.is_null() {
                                Json::Null
                            } else {
                                cut(&string(v), 100)
                            },
                        )
                    })
                    .collect(),
            );
            obj([
                ("answer", clipped(row, "answer", 100)),
                ("candidate", Json::Object(bounded)),
            ])
        })
        .collect();
    let diagnostic = map(recovery, "failure_diagnostic");
    let diagnostic = JsonObject::from_entries(
        diagnostic
            .iter()
            .filter_map(|(k, v)| {
                let value = match k {
                    "http_status" => v.clone(),
                    "reset_at" if valid_reset(v) => v.clone(),
                    "category" | "reason" | "source" | "provider_code" => cut(&string(v), 500),
                    _ => return None,
                };
                Some((k.to_string(), value))
            })
            .collect(),
    );
    obj([
        ("decision_id", clipped(recovery, "decision_id", 100)),
        ("choices", Json::Array(choices)),
        ("failure_diagnostic", Json::Object(diagnostic)),
    ])
}

fn valid_reset(value: &Json) -> bool {
    match value {
        Json::Int(n) => !n.exceeds_float(),
        Json::Float(n) => n.is_finite(),
        Json::Str(s) => reset_text(s),
        _ => false,
    }
}

fn reset_text(s: &str) -> bool {
    let Some((stamp, rest)) = s.split_at_checked(19) else {
        return false;
    };
    if s.chars().count() > 100
        || !stamp.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        })
    {
        return false;
    }
    let (fraction, zone) = if let Some(rest) = rest.strip_prefix('.') {
        let end = rest
            .find(|c| !compact_rows::decimal(c))
            .unwrap_or(rest.len());
        let (fraction, zone) = rest.split_at(end);
        if fraction.is_empty() || !fraction.chars().take(6).all(|c| c.is_ascii_digit()) {
            return false;
        }
        (Some(fraction), zone)
    } else {
        (None, rest)
    };
    let valid_zone = match zone.as_bytes() {
        [b'Z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => {
            h1.is_ascii_digit()
                && h2.is_ascii_digit()
                && [*h1, *h2] <= *b"23"
                && (b'0'..=b'5').contains(m1)
                && m2.is_ascii_digit()
        }
        _ => false,
    };
    if !valid_zone {
        return false;
    }
    let stamp = fraction.map_or_else(
        || s.to_string(),
        |digits| {
            let digits: String = digits.chars().take(6).collect();
            format!("{stamp}.{digits}{zone}")
        },
    );
    hf_domain::ctl::iso_parse::aware_micros(&stamp).is_some()
}
