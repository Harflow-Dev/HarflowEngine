#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{initial, task_id};
use hf_application::backend_stream::BackendStreamPolicy;
use hf_application::task_runtime::TerminalProjectionFacts;
use hf_domain::{
    process::ProcessExit,
    stream_observation::{
        DiagnosticSource, ExitObservation, FailureDiagnostic, StreamAccumulator, TerminalStatus,
    },
};
use hf_interfaces::task_runtime::{
    CapturedQuotaDiagnostic, quota_terminal_status, terminal_projection_with_intent,
    terminal_projection_with_quota,
};

struct FixedStreamPolicy;
impl BackendStreamPolicy for FixedStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, _: ExitObservation) -> TerminalStatus {
        if acc.failure_diagnostic.is_some() {
            TerminalStatus::Failed
        } else {
            TerminalStatus::Completed
        }
    }
}

fn quota_diagnostic(start: u64, end: u64) -> CapturedQuotaDiagnostic {
    CapturedQuotaDiagnostic {
        diagnostic: FailureDiagnostic {
            category: "usage_limit",
            reason: hf_domain::usage_limit::USAGE_LIMIT_REASON,
            source: DiagnosticSource::Stderr,
            reset_at: None,
        },
        start,
        end,
    }
}

fn near_limit_facts<'a>(
    task: &'a hf_domain::task_read::TaskId,
    title: &'a str,
) -> TerminalProjectionFacts<'a> {
    TerminalProjectionFacts {
        initial: hf_application::task_lifecycle::InitialProjectionFacts {
            title: Some(title),
            ..initial(task, "failed")
        },
        exit_code: 1,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    }
}

#[test]
fn stderr_quota_projection_is_canonical_and_omits_diagnostic_when_over_budget() {
    let task = task_id();
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "failed"),
        exit_code: 1,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let diagnostic = quota_diagnostic(3, 18);
    assert_eq!(
        quota_terminal_status(
            "claude",
            &FixedStreamPolicy,
            &diagnostic,
            ProcessExit::Code(1)
        )
        .unwrap(),
        "failed"
    );
    let (header, status) = terminal_projection_with_quota(&facts, &diagnostic).unwrap();
    assert_eq!(header, status);
    let value: serde_json::Value = serde_json::from_slice(&header).unwrap();
    assert_eq!(value["failure_diagnostic"]["category"], "usage_limit");
    assert_eq!(
        value["failure_diagnostic"]["reason"],
        hf_domain::usage_limit::USAGE_LIMIT_REASON
    );
    assert_eq!(value["failure_diagnostic"]["source"], "stderr");
    assert!(value["failure_diagnostic"].get("excerpt").is_none());

    let mut low = 1;
    let mut high = 6_000;
    while low < high {
        let mid = (low + high) / 2;
        let title = "界".repeat(mid);
        match terminal_projection_with_intent(&near_limit_facts(&task, &title), None, None) {
            Ok(baseline) if baseline.0.len() < 16_300 => low = mid + 1,
            Ok(_) | Err(_) => high = mid,
        }
    }
    let title = "界".repeat(low);
    let baseline =
        terminal_projection_with_intent(&near_limit_facts(&task, &title), None, None).unwrap();
    assert!(
        (16_300..=16_384).contains(&baseline.0.len()),
        "baseline is near but within the byte limit"
    );
    let large = near_limit_facts(&task, &title);
    let bounded = terminal_projection_with_quota(&large, &diagnostic).unwrap();
    assert_eq!(bounded, baseline, "over-budget overlay falls back exactly");
}
