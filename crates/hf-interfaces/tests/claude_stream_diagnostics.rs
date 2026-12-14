#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Usage-limit diagnostics read from JSON stream lines by `ClaudeStreamDecoder`.
mod claude_stream_support;
use claude_stream_support::*;
use hf_domain::{
    stream_observation::{DiagnosticSource, FailureDiagnostic, JsonText, ResetAt, StreamRecord},
    usage_limit::USAGE_LIMIT_REASON,
};
use serde_json::{Value, json};

fn diagnostic(line: &Value) -> Option<FailureDiagnostic> {
    facts(line).into_iter().find_map(|r| match r {
        StreamRecord::Diagnostic(d) => Some(d),
        _ => None,
    })
}
fn rate_limit(info: Value) -> Value {
    json!({"type": "rate_limit_event", "session_id": "s1", "rate_limit_info": info})
}
fn envelope(error: Value) -> Value {
    json!({"type": "error", "session_id": "s1", "error": error})
}
fn number(text: &str) -> Option<ResetAt> {
    Some(ResetAt::Number(JsonText(text.to_owned())))
}
fn stamp(text: &str) -> Option<ResetAt> {
    Some(ResetAt::Text(text.to_owned()))
}
fn expect(line: &Value, source: &'static str, reset: Option<ResetAt>) {
    let d = diagnostic(line).unwrap_or_else(|| panic!("diagnostic for {line}"));
    assert_eq!(d.category, "usage_limit", "{line}");
    assert_eq!(d.reason, USAGE_LIMIT_REASON, "{line}");
    assert_eq!(d.source, DiagnosticSource::Stream(source), "{line}");
    assert_eq!(d.reset_at, reset, "{line}");
}

#[test]
fn rejected_rate_limit_event_with_reset_values() {
    let src = "stream:rate_limit_event";
    let rows = [
        (json!("2026-01-02T03:04:05Z"), stamp("2026-01-02T03:04:05Z")),
        (
            json!("2026-01-02T03:04:05.123+02:00"),
            stamp("2026-01-02T03:04:05.123+02:00"),
        ),
        (json!(1735689600), number("1735689600")),
        (json!(1735689600.5), number("1735689600.5")),
        (json!(0), number("0")),
        (json!(1e16), number("1e+16")),
        (json!(-3), number("-3")),
        (json!("tomorrow"), None),
        (json!("2026-02-30T00:00:00Z"), None),
        (json!("2026-01-02T03:04:05"), None),
        (json!("2026-01-02T24:00:00Z"), None),
        (json!(true), None),
        (json!(null), None),
        (json!([1]), None),
        (json!({"a": 1}), None),
    ];
    for (value, reset) in rows {
        let line = rate_limit(json!({"status": "rejected", "resetsAt": value.clone()}));
        expect(&line, src, reset);
    }
    expect(&rate_limit(json!({"status": "rejected"})), src, None);
}
#[test]
fn rate_limit_event_that_is_not_rejected_gives_nothing() {
    let rows = [
        rate_limit(json!({"status": "allowed", "resetsAt": 1})),
        rate_limit(json!({"status": "Rejected"})),
        rate_limit(json!({"status": "allowed_warning"})),
        rate_limit(json!({"status": true})),
        rate_limit(json!({})),
        rate_limit(json!("rejected")),
        rate_limit(json!(null)),
        rate_limit(json!([{"status": "rejected"}])),
        json!({"type": "rate_limit_event", "session_id": "s1"}),
        json!({"type": "system", "session_id": "s1", "rate_limit_info": {"status": "rejected"}}),
    ];
    for line in rows {
        assert_eq!(diagnostic(&line), None, "{line}");
    }
}
#[test]
fn error_envelope_with_a_usage_code() {
    let src = "stream:error";
    let rows = [
        json!({"type": "rate_limit_error"}),
        json!({"type": "x", "code": "usage_limit_reached"}),
        json!({"name": "insufficient_quota"}),
        json!({"code": "rate_limit_exceeded"}),
        json!({"type": "rate_limit_error", "status": 429}),
        json!({"type": "rate_limit_error", "status_code": 429, "statusCode": 429}),
        json!({"type": "rate_limit_error", "data": {"statusCode": 429}}),
        // Only integers count as statuses.
        json!({"type": "rate_limit_error", "status": true}),
        json!({"type": "rate_limit_error", "status": 401.0}),
        json!({"type": "rate_limit_error", "status": "401"}),
        json!({"type": "rate_limit_error", "status": null}),
        json!({"type": "rate_limit_error", "status": 399}),
        json!({"type": "rate_limit_error", "status": 600}),
        json!({"type": "rate_limit_error", "status": 200}),
        // A non-string key does not hide a coded sibling.
        json!({"type": 5, "code": "rate_limit_error"}),
        json!({"type": "rate_limit_error", "data": "not an object"}),
        json!({"type": "rate_limit_error", "data": {"statusCode": "503"}}),
    ];
    for error in rows {
        expect(&envelope(error), src, None);
    }
}
#[test]
fn error_envelope_refused_statuses_are_not_usage_limits() {
    for status in [
        400, 401, 403, 404, 408, 418, 422, 499, 500, 502, 503, 504, 529,
    ] {
        for key in ["status", "status_code", "statusCode"] {
            let mut error = json!({"type": "rate_limit_error"});
            error[key] = json!(status);
            assert_eq!(diagnostic(&envelope(error.clone())), None, "{error}");
        }
        let nested = json!({"type": "rate_limit_error", "data": {"statusCode": status}});
        assert_eq!(diagnostic(&envelope(nested.clone())), None, "{nested}");
    }
}
#[test]
fn a_refused_status_wins_even_beside_a_429() {
    let error = json!({"type": "rate_limit_error", "status": 429, "statusCode": 503});
    assert_eq!(diagnostic(&envelope(error)), None);
}
#[test]
fn error_envelope_without_a_usage_code_gives_nothing() {
    let rows = [
        json!({"type": "overloaded_error"}),
        json!({"type": "invalid_request_error", "status": 429}),
        json!({"code": "rate_limit"}),
        json!({"name": "Rate_limit_error"}),
        json!({"message": "usage_limit_reached"}),
        json!({"code": 429}),
        json!({"code": ["rate_limit_error"]}),
        json!({}),
        json!("rate_limit_error"),
        json!(null),
        json!(["rate_limit_error"]),
    ];
    for error in rows {
        assert_eq!(diagnostic(&envelope(error.clone())), None, "{error}");
    }
    let wrong_type =
        json!({"type": "result", "session_id": "s1", "error": {"type": "rate_limit_error"}});
    assert_eq!(diagnostic(&wrong_type), None);
    let no_error = json!({"type": "error", "session_id": "s1"});
    assert_eq!(diagnostic(&no_error), None);
}
#[test]
fn error_envelope_reset_at_precedence() {
    let src = "stream:error";
    let valid = "2026-01-02T03:04:05Z";
    let other = "2027-01-02T03:04:05Z";
    let cases = [
        (json!({"reset_at": valid}), stamp(valid)),
        (json!({"data": {"reset_at": valid}}), stamp(valid)),
        (
            json!({"reset_at": valid, "data": {"reset_at": other}}),
            stamp(valid),
        ),
        // A present top-level key wins even when null or invalid.
        (json!({"reset_at": null, "data": {"reset_at": valid}}), None),
        (
            json!({"reset_at": "garbage", "data": {"reset_at": valid}}),
            None,
        ),
        (json!({"data": {"reset_at": null}}), None),
        (json!({"data": {"reset_at": "garbage"}}), None),
        (json!({"reset_at": 1700000000}), number("1700000000")),
        (json!({"data": {"reset_at": 2.5}}), number("2.5")),
        (json!({"reset_at": false}), None),
    ];
    for (mut extra, reset) in cases {
        extra["type"] = json!("rate_limit_error");
        expect(&envelope(extra), src, reset);
    }
}
#[test]
fn diagnostic_comes_before_the_session_fact() {
    let line = rate_limit(json!({"status": "rejected"}));
    let records = facts(&line);
    assert!(matches!(records[0], StreamRecord::Diagnostic(_)));
    assert_eq!(records[1], StreamRecord::Session("s1".into()));
}
#[test]
fn diagnostic_is_independent_of_the_line_type_fact() {
    // An assistant line that also carries an error envelope shape is not a diagnostic.
    let line = json!({"type": "assistant", "session_id": "s1", "error": {"type": "rate_limit_error"}, "message": {"content": []}});
    assert_eq!(diagnostic(&line), None);
}
