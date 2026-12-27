use hf_domain::{
    stream_observation::{DiagnosticSource, FailureDiagnostic},
    usage_limit::{USAGE_LIMIT_REASON, coded_stderr_diagnostic},
};

#[test]
fn coded_stderr_accepts_error_prefixes_and_codes() {
    let expected = Some(FailureDiagnostic {
        category: "usage_limit",
        reason: USAGE_LIMIT_REASON,
        source: DiagnosticSource::Stderr,
        reset_at: None,
    });
    for line in [
        "Error: usage_limit_reached",
        "API Error: 429 insufficient_quota",
        "Provider_Error: rate_limit_error",
        "HTTP ERROR: rate_limit_exceeded",
        "RateLimitError: rate_limit_exceeded",
        "AP\u{131} Error: insufficient_quota",
        "AP\u{130} Error: insufficient_quota",
        "Prov\u{131}der Error: insufficient_quota",
    ] {
        assert_eq!(coded_stderr_diagnostic(line), expected, "{line}");
    }
}

#[test]
fn coded_stderr_requires_prefix_and_code_and_honors_vetoes() {
    for line in [
        "Error: You've hit your limit",
        "Error: Credit balance is too low",
        "Warning: usage_limit_reached",
        "Error: usage_limit_reached_extra",
        "Error: 401 usage_limit_reached",
        "Error: 403 usage_limit_reached",
        "Error: 500 usage_limit_reached",
        "Error: 502 usage_limit_reached",
        "Error: 503 usage_limit_reached",
        "Error: 504 usage_limit_reached",
        "Error: 529 usage_limit_reached",
        "Error: model_not_found usage_limit_reached",
    ] {
        assert_eq!(coded_stderr_diagnostic(line), None, "{line}");
    }
}
