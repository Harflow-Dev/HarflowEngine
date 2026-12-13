//! Usage-limit stderr matching and reset-time validation, as hand-written matchers.
//! Evidence: HarflowMCP 3ce4b9d backends/workflow_diagnostics.py:114-178 (`stderr_usage_limit`,
//! `valid_reset_value`). Python `\b` and `\w` use `text::py_is_word` (a table generated from Python's `re`).
use crate::{
    stream_observation::{DiagnosticSource, FailureDiagnostic},
    text::py_is_word as is_word,
};

pub const USAGE_LIMIT_REASON: &str =
    "Provider rejected this turn because its usage limit was reached.";
pub const USAGE_CODES: [&str; 4] = [
    "usage_limit_reached",
    "insufficient_quota",
    "rate_limit_exceeded",
    "rate_limit_error",
];
/// Statuses that mean a provider outage, never a quota.
pub const OUTAGE_STATUSES: [i64; 5] = [500, 502, 503, 504, 529];

/// `re.search(r"\bword\b", text)` for a word made of word characters.
pub fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + word.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}
fn has_error_prefix(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["api", "provider", "http"].iter().any(|head| {
        lower.strip_prefix(head).is_some_and(|rest| {
            rest.strip_prefix([' ', '_'])
                .is_some_and(|rest| rest.starts_with("error"))
        })
    }) || lower.starts_with("error")
        || lower.starts_with("ratelimiterror")
}
/// `stderr_usage_limit(line, claude=True)`.
pub fn claude_stderr_diagnostic(line: &str) -> Option<FailureDiagnostic> {
    if !has_error_prefix(line) {
        return None;
    }
    let rejected = [
        "401",
        "403",
        "500",
        "502",
        "503",
        "504",
        "529",
        "model_not_found",
    ];
    if rejected.iter().any(|w| contains_word(line, w)) {
        return None;
    }
    let coded = USAGE_CODES.iter().any(|c| contains_word(line, c));
    if !coded
        && !line.contains("You've hit your limit")
        && !line.contains("Credit balance is too low")
    {
        return None;
    }
    Some(FailureDiagnostic {
        category: "usage_limit",
        reason: USAGE_LIMIT_REASON,
        source: DiagnosticSource::Stderr,
        reset_at: None,
    })
}
/// The string arm of `valid_reset_value`: at most 100 characters, full-matching
/// `YYYY-MM-DDTHH:MM:SS[.f+](Z|+-HH:MM)` and a real calendar time.
pub fn valid_reset_text(value: &str) -> bool {
    if value.chars().count() > 100 || !value.is_ascii() {
        return false;
    }
    let b = value.as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        let s = value.get(from..from + len)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(min), Some(sec)) = (
        num(0, 4),
        num(5, 2),
        num(8, 2),
        num(11, 2),
        num(14, 2),
        num(17, 2),
    ) else {
        return false;
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return false;
    }
    let mut at = 19;
    if b[at] == b'.' {
        let digits = b[at + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            return false;
        }
        at += 1 + digits;
    }
    let zone = &value[at..];
    let zone_ok = zone == "Z"
        || (zone.len() == 6
            && (zone.as_bytes()[0] == b'+' || zone.as_bytes()[0] == b'-')
            && zone.as_bytes()[3] == b':'
            && num(at + 1, 2).is_some_and(|h| h <= 23)
            && num(at + 4, 2).is_some_and(|m| m <= 59));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    zone_ok && year >= 1 && (1..=days).contains(&day) && hour < 24 && min < 60 && sec < 60
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::stream_observation::*;

    #[test]
    fn stderr_lines_accepted() {
        for line in [
            "Error: usage_limit_reached",
            "API Error: 429 rate_limit_error",
            "api_error: insufficient_quota",
            "RateLimitError: rate_limit_exceeded",
            "Error: You've hit your limit",
            "Error: Credit balance is too low",
            "Error: \u{24b6}usage_limit_reached",
            "Error: usage_limit_reached\u{903}",
            "HTTP error: usage_limit_reached",
            "provider_error: insufficient_quota",
        ] {
            let d = claude_stderr_diagnostic(line).unwrap_or_else(|| panic!("accepted: {line}"));
            assert_eq!(d.category, "usage_limit");
            assert_eq!(d.reason, USAGE_LIMIT_REASON);
            assert_eq!(d.source, DiagnosticSource::Stderr);
            assert_eq!(d.reset_at, None);
        }
    }

    #[test]
    fn stderr_lines_rejected() {
        for line in [
            "Error: 401 rate_limit_error",
            "Error: 403 usage_limit_reached",
            "Error: 503 usage_limit_reached",
            "Error: 529 insufficient_quota",
            "Error: model_not_found",
            "note: usage_limit_reached",
            "Error: usage_limit_reached_x",
            "Error: xusage_limit_reached",
            "Error: usage_limit_reachedé",
            "Error: 503\u{903} usage_limit_reached",
            "Error: something else failed",
            "the user asked about usage limits",
            "",
        ] {
            assert!(claude_stderr_diagnostic(line).is_none(), "rejected: {line}");
        }
    }

    #[test]
    fn contains_word_boundaries() {
        assert!(contains_word("a 503 b", "503"));
        assert!(contains_word("503", "503"));
        assert!(contains_word("x:503.", "503"));
        assert!(!contains_word("5031", "503"));
        assert!(!contains_word("1503", "503"));
        assert!(!contains_word("a_503", "503"));
        assert!(!contains_word("503_a", "503"));
        assert!(!contains_word("é503", "503"));
        assert!(!contains_word("503é", "503"));
        assert!(contains_word("é 503 é", "503"));
        assert!(contains_word("5031 503", "503"));
        assert!(!contains_word("", "503"));
        // Rust is_alphanumeric differs from Python \w on these.
        assert!(!contains_word("x_503", "503"));
        assert!(contains_word("503\u{903}", "503"));
        assert!(contains_word("\u{24b6}503", "503"));
    }

    #[test]
    fn reset_text_accepted() {
        for v in [
            "2026-12-13T10:00:00Z",
            "2026-12-13T10:00:00.123+07:00",
            "2026-12-13T10:00:00-23:59",
            "2024-02-29T00:00:00Z",
            "2000-02-29T23:59:59Z",
            "2026-12-31T23:59:59.9Z",
        ] {
            assert!(valid_reset_text(v), "accepted: {v}");
        }
    }

    #[test]
    fn reset_text_rejected() {
        let long = format!("2026-12-13T10:00:00.{}Z", "1".repeat(100));
        for v in [
            "2026-02-30T10:00:00Z",
            "2026-13-01T10:00:00Z",
            "2026-00-10T10:00:00Z",
            "2026-04-31T10:00:00Z",
            "2026-12-00T10:00:00Z",
            "2025-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-12-13T24:00:00Z",
            "2026-12-13T10:60:00Z",
            "2026-12-13T10:00:60Z",
            "2026-12-13T10:00:00+24:00",
            "2026-12-13T10:00:00+07:60",
            "2026-12-13T10:00:00",
            "2026-12-13 10:00:00Z",
            "2026-12-13T10:00:00.Z",
            "2026-12-13T10:00:00+0700",
            "2026-12-13T10:00:00z",
            "0000-01-01T00:00:00Z",
            "2026-12-13T10:00:00Z ",
            "",
            "x",
            "\u{0662}\u{0660}26-12-13T10:00:00Z",
            long.as_str(),
        ] {
            assert!(!valid_reset_text(v), "rejected: {v}");
        }
    }
}
