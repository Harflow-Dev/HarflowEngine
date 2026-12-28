#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{initial, task_id};
use hf_application::{
    backend_stream::BackendStreamPolicy,
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    ownership::{Digest, Id, Phase, PreparedRequest, Snapshot},
    process::ProcessExit,
    stream_observation::{
        DiagnosticSource, ExitObservation, FailureDiagnostic, JsonText, ResetAt, StreamAccumulator,
        TerminalStatus,
    },
    task_lifecycle::{ExecutionObservation, LifecycleBinding, LifecycleEvidence},
};
use hf_interfaces::task_runtime::{
    CanonicalQuotaTerminalProjection, CapturedQuotaDiagnostic, QuotaSettlementFacts,
    quota_terminal_status, task_finished_observed, terminal_projection_with_quota,
};

struct Policy;
impl BackendStreamPolicy for Policy {
    fn classify(&self, _: &StreamAccumulator, _: ExitObservation) -> TerminalStatus {
        TerminalStatus::Failed
    }
}

struct Facts<'a> {
    projection: TerminalProjectionFacts<'a>,
    previous: ExecutionObservation,
    final_observation: ExecutionObservation,
    stderr_end: u64,
    evidence: LifecycleEvidence,
    diagnostic: CapturedQuotaDiagnostic,
    header: Vec<u8>,
    status: Vec<u8>,
    event: Vec<u8>,
}

impl Facts<'_> {
    fn validate(&self, stdout_end: u64) -> Result<(), InvalidIntent> {
        CanonicalQuotaTerminalProjection {
            policy: &Policy,
            diagnostic: &self.diagnostic,
            settlement: QuotaSettlementFacts {
                previous: &self.previous,
                final_observation: &self.final_observation,
                stdout_end,
                stderr_end: self.stderr_end,
            },
        }
        .validate(
            &self.evidence,
            &self.projection,
            &self.header,
            &self.status,
            &self.event,
            7,
        )
    }
}

fn evidence(
    task: &hf_domain::task_read::TaskId,
    observation: ExecutionObservation,
) -> LifecycleEvidence {
    let operation = Id::new("1".repeat(32)).unwrap();
    let attempt = Id::new("2".repeat(32)).unwrap();
    let generation = Id::new("3".repeat(32)).unwrap();
    LifecycleEvidence {
        binding: LifecycleBinding {
            task: task.clone(),
            operation: operation.clone(),
            attempt: attempt.clone(),
            generation: generation.clone(),
        },
        revision: 1,
        ownership: Snapshot {
            request: PreparedRequest {
                operation,
                session: Id::new("4".repeat(32)).unwrap(),
                reservation: Id::new("5".repeat(32)).unwrap(),
                attempt,
                generation,
                digest: Digest::new("a".repeat(64)).unwrap(),
                payload: Vec::new(),
            },
            phase: Phase::SpawnObserved,
            revision: 1,
            cancelled: false,
            owner: None,
            child: None,
        },
        cancel: None,
        observation,
    }
}

fn fixture(task: &hf_domain::task_read::TaskId) -> Facts<'_> {
    let projection = TerminalProjectionFacts {
        initial: initial(task, "failed"),
        exit_code: 1,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let previous = ExecutionObservation {
        stdout_end: 18,
        stderr_end: 18,
        ..ExecutionObservation::default()
    };
    let final_observation = ExecutionObservation {
        exit: ProcessExit::Code(1),
        drained: true,
        input_closed: true,
        ..previous.clone()
    };
    let diagnostic = CapturedQuotaDiagnostic {
        diagnostic: FailureDiagnostic {
            category: "usage_limit",
            reason: hf_domain::usage_limit::USAGE_LIMIT_REASON,
            source: DiagnosticSource::Stream("stream:rate_limit_event"),
            reset_at: Some(ResetAt::Number(JsonText("1760000000".into()))),
        },
        start: 3,
        end: 18,
    };
    let (header, status) = terminal_projection_with_quota(&projection, &diagnostic).unwrap();
    let event = task_finished_observed(&projection, 7, &final_observation).unwrap();
    Facts {
        projection,
        previous: previous.clone(),
        final_observation,
        stderr_end: 18,
        evidence: evidence(task, previous),
        diagnostic,
        header,
        status,
        event,
    }
}

#[test]
fn stream_error_validator_uses_stdout_range_even_when_stderr_reaches_farther() {
    let task = task_id();
    let mut facts = fixture(&task);
    facts.diagnostic.diagnostic.source = DiagnosticSource::Stream("stream:error");
    facts.diagnostic.diagnostic.reset_at = Some(ResetAt::Text("2026-12-14T10:00:00+07:00".into()));
    (facts.header, facts.status) =
        terminal_projection_with_quota(&facts.projection, &facts.diagnostic).unwrap();
    assert_eq!(facts.validate(18), Ok(()));

    facts.diagnostic.end = 19;
    facts.stderr_end = 19;
    facts.previous.stderr_end = 19;
    facts.final_observation.stderr_end = 19;
    facts.evidence = evidence(&task, facts.previous.clone());
    (facts.header, facts.status) =
        terminal_projection_with_quota(&facts.projection, &facts.diagnostic).unwrap();
    assert!(
        facts.validate(18).is_err(),
        "stderr endpoint 19 cannot authorize a stream:error range ending at 19 when stdout ends at 18"
    );
}

#[test]
fn quota_validator_binds_stdout_range_to_its_own_endpoint_and_limit() {
    let task = task_id();
    let mut facts = fixture(&task);
    assert_eq!(facts.validate(18), Ok(()));
    assert!(
        facts.validate(17).is_err(),
        "attested stdout endpoint mismatch"
    );
    facts.diagnostic.end = 19;
    assert!(
        facts.validate(18).is_err(),
        "diagnostic beyond committed stdout"
    );

    facts.diagnostic.start = 0;
    facts.diagnostic.end = 1_048_577;
    facts.previous.stdout_end = 1_048_577;
    facts.final_observation.stdout_end = 1_048_577;
    facts.evidence = evidence(&task, facts.previous.clone());
    let (_, _) = terminal_projection_with_quota(&facts.projection, &facts.diagnostic).unwrap();
    assert_eq!(
        facts.validate(1_048_577),
        Ok(()),
        "exact strict stdout limit"
    );

    facts.diagnostic.end = 1_048_578;
    facts.previous.stdout_end = 1_048_578;
    facts.final_observation.stdout_end = 1_048_578;
    facts.evidence = evidence(&task, facts.previous.clone());
    assert!(
        facts.validate(1_048_578).is_err(),
        "strict stdout source span limit"
    );
}

#[test]
fn quota_classifier_refuses_invalid_typed_reset_values() {
    let task = task_id();
    let mut facts = fixture(&task);
    facts.diagnostic.diagnostic.reset_at = Some(ResetAt::Number(JsonText("true".into())));
    assert!(
        quota_terminal_status("claude", &Policy, &facts.diagnostic, ProcessExit::Code(1)).is_err()
    );
    facts.diagnostic.diagnostic.reset_at = Some(ResetAt::Text("tomorrow".into()));
    assert!(
        quota_terminal_status("claude", &Policy, &facts.diagnostic, ProcessExit::Code(1)).is_err()
    );
}

#[test]
fn claude_settlement_refuses_turn_failed_quota_source() {
    let task = task_id();
    let mut facts = fixture(&task);
    assert_eq!(facts.validate(18), Ok(()));
    facts.diagnostic.diagnostic.source = DiagnosticSource::Stream("stream:turn.failed");
    assert_eq!(facts.validate(18), Err(InvalidIntent));
    assert_eq!(
        quota_terminal_status("claude", &Policy, &facts.diagnostic, ProcessExit::Code(1)),
        Err(InvalidIntent)
    );
    assert_eq!(
        terminal_projection_with_quota(&facts.projection, &facts.diagnostic),
        Err(InvalidIntent)
    );
}

#[test]
fn codex_settlement_admits_its_three_quota_sources() {
    let task = task_id();
    let mut facts = fixture(&task);
    facts.projection.initial.backend = "codex";
    for source in [
        DiagnosticSource::Stream("stream:turn.failed"),
        DiagnosticSource::Stream("stream:error"),
        DiagnosticSource::Stderr,
    ] {
        facts.diagnostic.diagnostic.source = source;
        facts.diagnostic.diagnostic.reset_at = None;
        (facts.header, facts.status) =
            terminal_projection_with_quota(&facts.projection, &facts.diagnostic).unwrap();
        assert_eq!(facts.validate(18), Ok(()));
    }
    facts.diagnostic.diagnostic.source = DiagnosticSource::Stream("stream:rate_limit_event");
    assert_eq!(facts.validate(18), Err(InvalidIntent));
}
