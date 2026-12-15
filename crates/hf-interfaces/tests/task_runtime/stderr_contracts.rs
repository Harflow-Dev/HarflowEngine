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
        DiagnosticSource, ExitObservation, FailureDiagnostic, StreamAccumulator, TerminalStatus,
    },
    task_lifecycle::{CancelIntent, ExecutionObservation, LifecycleBinding, LifecycleEvidence},
};
use hf_interfaces::task_runtime::{
    CanonicalQuotaTerminalProjection, CapturedQuotaDiagnostic, QuotaSettlementFacts,
    task_finished_observed, terminal_projection_with_intent, terminal_projection_with_quota,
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

struct Fixture<'a> {
    facts: TerminalProjectionFacts<'a>,
    previous: ExecutionObservation,
    final_observation: ExecutionObservation,
    evidence: LifecycleEvidence,
    diagnostic: CapturedQuotaDiagnostic,
    header: Vec<u8>,
    status: Vec<u8>,
    event: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Candidate<'f, 'data> {
    facts: &'f TerminalProjectionFacts<'data>,
    previous: &'f ExecutionObservation,
    final_observation: &'f ExecutionObservation,
    evidence: &'f LifecycleEvidence,
    diagnostic: &'f CapturedQuotaDiagnostic,
    header: &'f [u8],
    status: &'f [u8],
    event: &'f [u8],
}
impl Candidate<'_, '_> {
    fn validate(self) -> Result<(), InvalidIntent> {
        CanonicalQuotaTerminalProjection {
            policy: &FixedStreamPolicy,
            diagnostic: self.diagnostic,
            settlement: QuotaSettlementFacts {
                previous: self.previous,
                final_observation: self.final_observation,
                stdout_end: self.final_observation.stdout_end,
                stderr_end: self.final_observation.stderr_end,
            },
        }
        .validate(
            self.evidence,
            self.facts,
            self.header,
            self.status,
            self.event,
            7,
        )
    }
}

fn diagnostic(start: u64, end: u64) -> CapturedQuotaDiagnostic {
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

fn make_evidence(
    task: &hf_domain::task_read::TaskId,
    observation: ExecutionObservation,
    cancel: Option<CancelIntent>,
) -> LifecycleEvidence {
    let operation = Id::new("1".repeat(32)).unwrap();
    let attempt = Id::new("2".repeat(32)).unwrap();
    let generation = Id::new("3".repeat(32)).unwrap();
    let request = PreparedRequest {
        operation: operation.clone(),
        session: Id::new("4".repeat(32)).unwrap(),
        reservation: Id::new("5".repeat(32)).unwrap(),
        attempt: attempt.clone(),
        generation: generation.clone(),
        digest: Digest::new("a".repeat(64)).unwrap(),
        payload: Vec::new(),
    };
    LifecycleEvidence {
        binding: LifecycleBinding {
            task: task.clone(),
            operation,
            attempt,
            generation,
        },
        revision: 1,
        ownership: Snapshot {
            request,
            phase: Phase::SpawnObserved,
            revision: 1,
            cancelled: false,
            owner: None,
            child: None,
        },
        cancel,
        observation,
    }
}

fn fixture<'a>(task: &'a hf_domain::task_read::TaskId) -> Fixture<'a> {
    let facts = TerminalProjectionFacts {
        initial: initial(task, "failed"),
        exit_code: 1,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let previous = ExecutionObservation {
        stderr_end: 18,
        ..ExecutionObservation::default()
    };
    let final_observation = ExecutionObservation {
        exit: ProcessExit::Code(1),
        drained: true,
        input_closed: true,
        stderr_end: 18,
        ..previous.clone()
    };
    let evidence = make_evidence(task, previous.clone(), None);
    let diagnostic = diagnostic(3, 18);
    let (header, status) = terminal_projection_with_quota(&facts, &diagnostic).unwrap();
    let event = task_finished_observed(&facts, 7, &final_observation).unwrap();
    Fixture {
        facts,
        previous,
        final_observation,
        evidence,
        diagnostic,
        header,
        status,
        event,
    }
}

fn candidate<'f, 'data>(f: &'f Fixture<'data>) -> Candidate<'f, 'data> {
    Candidate {
        facts: &f.facts,
        previous: &f.previous,
        final_observation: &f.final_observation,
        evidence: &f.evidence,
        diagnostic: &f.diagnostic,
        header: &f.header,
        status: &f.status,
        event: &f.event,
    }
}

fn reject(candidate: Candidate<'_, '_>) {
    assert!(candidate.validate().is_err());
}

#[test]
fn stderr_validator_accepts_normal_and_near_limit_fallback_projections() {
    let task = task_id();
    let f = fixture(&task);
    assert_eq!(candidate(&f).validate(), Ok(()));

    let baseline = terminal_projection_with_intent(&f.facts, None, None).unwrap();
    let diagnostic_size = f.header.len() - baseline.0.len();
    let target = 16_384 - diagnostic_size + 1;
    let mut low = 1;
    let mut high = 6_000;
    while low < high {
        let mid = (low + high) / 2;
        let title = "界".repeat(mid);
        let large = near_limit_facts(&task, &title);
        match terminal_projection_with_intent(&large, None, None) {
            Ok((header, _)) if header.len() < target => low = mid + 1,
            Ok(_) | Err(_) => high = mid,
        }
    }
    let title = "界".repeat(low);
    let facts = near_limit_facts(&task, &title);
    let baseline = terminal_projection_with_intent(&facts, None, None).unwrap();
    assert!((target..=16_384).contains(&baseline.0.len()));
    let diagnostic = diagnostic(3, 18);
    let bounded = terminal_projection_with_quota(&facts, &diagnostic).unwrap();
    assert_eq!(
        bounded, baseline,
        "diagnostic overlay crosses the byte limit"
    );
    let event = task_finished_observed(&facts, 7, &f.final_observation).unwrap();
    let large_candidate = Candidate {
        facts: &facts,
        header: &bounded.0,
        status: &bounded.1,
        event: &event,
        ..candidate(&f)
    };
    assert_eq!(large_candidate.validate(), Ok(()));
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
fn stderr_validator_rejects_endpoint_and_previous_evidence_mismatches() {
    let task = task_id();
    let f = fixture(&task);
    let wrong_end = ExecutionObservation {
        stderr_end: 17,
        ..f.final_observation.clone()
    };
    reject(Candidate {
        final_observation: &wrong_end,
        ..candidate(&f)
    });

    let wrong_previous = ExecutionObservation {
        normalized_event_bytes: 1,
        ..f.previous.clone()
    };
    reject(Candidate {
        previous: &wrong_previous,
        ..candidate(&f)
    });
}

#[test]
fn stderr_validator_rejects_empty_oversized_and_uncommitted_source_ranges() {
    let task = task_id();
    let f = fixture(&task);
    for diag in [diagnostic(3, 3), diagnostic(3, 19)] {
        reject(Candidate {
            diagnostic: &diag,
            ..candidate(&f)
        });
    }

    let end = 65_538;
    let previous = ExecutionObservation {
        stderr_end: end,
        ..f.previous.clone()
    };
    let final_observation = ExecutionObservation {
        stderr_end: end,
        ..f.final_observation.clone()
    };
    let evidence = make_evidence(&task, previous.clone(), None);
    let oversized = diagnostic(0, end);
    reject(Candidate {
        previous: &previous,
        final_observation: &final_observation,
        evidence: &evidence,
        diagnostic: &oversized,
        ..candidate(&f)
    });
}

#[test]
fn stderr_validator_rejects_loss_gaps_incomplete_drain_cancellation_and_exit_mismatch() {
    let task = task_id();
    let f = fixture(&task);
    for changed in [
        ExecutionObservation {
            capture_known_loss: true,
            ..f.final_observation.clone()
        },
        ExecutionObservation {
            observation_gap: true,
            ..f.final_observation.clone()
        },
        ExecutionObservation {
            drained: false,
            ..f.final_observation.clone()
        },
        ExecutionObservation {
            input_closed: false,
            ..f.final_observation.clone()
        },
        ExecutionObservation {
            exit: ProcessExit::Code(2),
            ..f.final_observation.clone()
        },
    ] {
        reject(Candidate {
            final_observation: &changed,
            ..candidate(&f)
        });
    }
    let changed_facts = TerminalProjectionFacts {
        initial: f.facts.initial,
        exit_code: 2,
        finished_at: f.facts.finished_at,
        output_drained: f.facts.output_drained,
        launch_metadata: f.facts.launch_metadata,
    };
    reject(Candidate {
        facts: &changed_facts,
        ..candidate(&f)
    });
    let cancelled = make_evidence(
        &task,
        f.previous.clone(),
        Some(CancelIntent {
            sequence: 1,
            reason: "user_requested".into(),
            accepted_at: "2026-01-10T10:01:00+00:00".into(),
        }),
    );
    reject(Candidate {
        evidence: &cancelled,
        ..candidate(&f)
    });
}

#[test]
fn stderr_validator_rejects_unsupported_diagnostic_and_altered_projection_bytes() {
    let task = task_id();
    let f = fixture(&task);
    let unsupported = CapturedQuotaDiagnostic {
        diagnostic: FailureDiagnostic {
            category: "service_unavailable",
            ..f.diagnostic.diagnostic.clone()
        },
        ..f.diagnostic.clone()
    };
    reject(Candidate {
        diagnostic: &unsupported,
        ..candidate(&f)
    });
    for (header, status, event) in [
        (b"{}".as_slice(), f.status.as_slice(), f.event.as_slice()),
        (f.header.as_slice(), b"{}".as_slice(), f.event.as_slice()),
        (f.header.as_slice(), f.status.as_slice(), b"{}".as_slice()),
    ] {
        reject(Candidate {
            header,
            status,
            event,
            ..candidate(&f)
        });
    }
}
