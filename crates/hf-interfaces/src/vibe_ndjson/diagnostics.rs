//! Payment and quota evidence from HarflowMCP backends/vibe_provider_errors.py and vibe.py.
use crate::stream_diagnostics::{diagnostic, error_envelope};
use hf_domain::{
    stream_observation::{
        DiagnosticSource, FailureDiagnostic, StreamAccumulator, StreamRecord, TurnRecord,
    },
    usage_limit::{USAGE_LIMIT_REASON, coded_stderr_diagnostic},
};
use serde_json::Value;

const PAYMENT_REASON: &str = "Provider rejected this turn with HTTP 402 (Payment Required). Check the provider's billing and usage limits; the precise cause was not established.";
const DETAIL: &str = "For more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/402: Usage limit exceeded";

pub(super) fn observe_event(event: &Value, facts: &mut StreamAccumulator) {
    if event["type"] != "error" {
        return;
    }
    let Some(error) = event["error"].as_object() else {
        return;
    };
    let source = "stream:error";
    let statuses = [
        &event["error"]["status"],
        &event["error"]["status_code"],
        &event["error"]["statusCode"],
    ];
    let payment = statuses.iter().any(|v| v.as_i64() == Some(402))
        && statuses
            .iter()
            .all(|v| v.is_null() || v.as_i64() == Some(402));
    let quota = ["type", "code", "name"].iter().any(|key| {
        matches!(
            error.get(*key).and_then(Value::as_str),
            Some("usage_limit" | "usage_limit_reached" | "insufficient_quota")
        )
    });
    if let Some(quota) = (payment && quota)
        .then(|| diagnostic(source, None))
        .or_else(|| error_envelope(error, source, None))
    {
        facts.apply(StreamRecord::Turn(TurnRecord::QuotaConfirmed(quota)));
    } else if payment {
        facts.apply(StreamRecord::Diagnostic(payment_error(
            DiagnosticSource::Stream(source),
        )));
    }
}

pub(super) fn observe_stderr(line: &str, facts: &mut StreamAccumulator, pending: &mut bool) {
    // Measured with vibe 3.2.4 (docs/migration-receipts/P24b.md); HarflowMCP does not read this line.
    if line == "Stopped: turn_limit" {
        facts.apply(StreamRecord::Turn(TurnRecord::StoppedAtTurnLimit));
    }
    if std::mem::take(pending) && line == DETAIL {
        if facts
            .failure_diagnostic
            .as_ref()
            .is_some_and(|d| d.category == "provider_error" && d.source == DiagnosticSource::Stderr)
        {
            facts.apply(StreamRecord::Turn(TurnRecord::QuotaConfirmed(
                FailureDiagnostic {
                    category: "usage_limit",
                    reason: USAGE_LIMIT_REASON,
                    source: DiagnosticSource::Stderr,
                    reset_at: None,
                },
            )));
        }
    } else if line
        .strip_prefix("Error: Client error '402 Payment Required' for url '")
        .and_then(|rest| rest.strip_suffix('\''))
        .is_some_and(|url| !url.is_empty() && !url.contains(['\r', '\n']))
    {
        *pending = true;
        facts.apply(StreamRecord::Diagnostic(payment_error(
            DiagnosticSource::Stderr,
        )));
    }
    if facts.failure_diagnostic.is_none()
        && let Some(diagnostic) = coded_stderr_diagnostic(line)
    {
        facts.apply(StreamRecord::Diagnostic(diagnostic));
    }
}

fn payment_error(source: DiagnosticSource) -> FailureDiagnostic {
    FailureDiagnostic {
        category: "provider_error",
        reason: PAYMENT_REASON,
        source,
        reset_at: None,
    }
}
