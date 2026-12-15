#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{initial, task_id};
use hf_application::backend_stream::BackendStreamPolicy;
use hf_application::task_runtime::TerminalProjectionValidator;
use hf_application::task_runtime::{InvalidIntent, TerminalProjectionFacts};
use hf_domain::{
    ownership::{Digest, Id, Phase, PreparedRequest, Snapshot},
    process::ProcessExit,
    stream_observation::{
        DiagnosticSource, ExitObservation, FailureDiagnostic, StreamAccumulator, TerminalStatus,
    },
    task_lifecycle::{
        CancelIntent, ExecutionObservation, LifecycleBinding, LifecycleEvidence, ResultWitness,
    },
};
use hf_interfaces::task_runtime::{
    BlobChunk, BlobTransfer, CHUNK_BYTES, CanonicalTerminalSummaryProjection, FRAME_BYTES,
    StderrDiagnostic, decode_chunk, encode_chunk, encode_live_message, stderr_terminal_status,
    successful_result_summary, task_finished, task_finished_observed, terminal_projection,
    terminal_projection_with_intent, terminal_projection_with_stderr,
    terminal_projection_with_summary,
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

fn quota_diagnostic(start: u64, end: u64) -> StderrDiagnostic {
    StderrDiagnostic {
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
        stderr_terminal_status(&FixedStreamPolicy, &diagnostic, ProcessExit::Code(1)).unwrap(),
        "failed"
    );
    let (header, status) = terminal_projection_with_stderr(&facts, &diagnostic).unwrap();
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
    let bounded = terminal_projection_with_stderr(&large, &diagnostic).unwrap();
    assert_eq!(bounded, baseline, "over-budget overlay falls back exactly");
}

fn digest() -> Digest {
    Digest::new("a".repeat(64)).unwrap()
}

#[test]
fn live_input_is_one_canonical_jsonl_user_message_and_prompt_is_not_reinterpreted() {
    let prompt = "Review this line\n\"as text\" --dangerously-skip-permissions";
    let encoded = encode_live_message(prompt).unwrap();
    assert_eq!(encoded.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(encoded.last(), Some(&b'\n'));
    let decoded: serde_json::Value = serde_json::from_slice(&encoded[..encoded.len() - 1]).unwrap();
    assert_eq!(decoded["type"], "user");
    assert_eq!(decoded["message"]["role"], "user");
    assert_eq!(decoded["message"]["content"][0]["text"], prompt);
    assert_eq!(
        encode_live_message(&"x".repeat(4 * 1024 * 1024 + 1)),
        Err(InvalidIntent)
    );
}

#[test]
fn counted_chunks_preserve_order_and_refuse_replay_or_partial_completion() {
    let bytes = vec![b'p'; CHUNK_BYTES + 7];
    let mut transfer = BlobTransfer::new(bytes.len() as u32, digest(), 4 * 1024 * 1024).unwrap();
    let first = BlobChunk {
        offset: 0,
        total: bytes.len() as u32,
        digest: digest(),
        bytes: bytes[..CHUNK_BYTES].to_vec(),
    };
    let second = BlobChunk {
        offset: CHUNK_BYTES as u32,
        total: bytes.len() as u32,
        digest: digest(),
        bytes: bytes[CHUNK_BYTES..].to_vec(),
    };
    for chunk in [&first, &second] {
        let frame = encode_chunk(chunk).unwrap();
        assert!(frame.len() <= FRAME_BYTES);
        assert_eq!(decode_chunk(&frame).unwrap(), *chunk);
        transfer.push(chunk).unwrap();
    }
    assert_eq!(transfer.finish().unwrap(), (bytes, digest()));

    let mut replay = BlobTransfer::new(2, digest(), 2).unwrap();
    let chunk = BlobChunk {
        offset: 1,
        total: 2,
        digest: digest(),
        bytes: b"b".to_vec(),
    };
    assert!(replay.push(&chunk).is_err());
    let partial = BlobTransfer::new(2, digest(), 2).unwrap();
    assert!(partial.finish().is_err());
}

#[test]
fn terminal_projection_requires_drain_and_only_builds_typed_task_finished() {
    let task = task_id();
    let initial = initial(&task, "completed");
    let facts = TerminalProjectionFacts {
        initial,
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let (header, status) = terminal_projection(&facts).unwrap();
    assert_eq!(header, status);
    let event = task_finished(&facts, 1).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&event).unwrap();
    assert_eq!(parsed["kind"], "task_finished");
    assert_eq!(parsed["status"], "completed");
    assert!(
        terminal_projection(&TerminalProjectionFacts {
            output_drained: false,
            ..facts
        })
        .is_err()
    );
}

#[test]
fn terminal_summary_reports_only_the_durable_normalized_omission_count() {
    let task = task_id();
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "completed"),
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let mut observation = ExecutionObservation::default();
    let no_omissions = task_finished_observed(&facts, 7, &observation).unwrap();
    let ordinary = task_finished(&facts, 7).unwrap();
    assert_eq!(no_omissions, ordinary);

    observation.omitted_events = 3;
    let disclosed = task_finished_observed(&facts, 7, &observation).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&disclosed).unwrap();
    assert_eq!(document["summary"], "3 normalized events omitted.");
    assert_eq!(document["seq"], 7);
    assert_eq!(document["task_id"], task.as_str());
}

#[test]
fn result_summary_accepts_only_bounded_successful_root_text() {
    let text = "Résumé ☕ — 日本語";
    let success = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": text
    });
    assert_eq!(
        successful_result_summary(&serde_json::to_vec(&success).unwrap()).unwrap(),
        Some(text.to_owned())
    );

    let error = serde_json::json!({
        "type": "result",
        "subtype": "error",
        "is_error": true,
        "result": "partial"
    });
    assert_eq!(
        successful_result_summary(&serde_json::to_vec(&error).unwrap()).unwrap(),
        None
    );
    let child = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "parent_tool_use_id": "toolu_child",
        "result": "nested"
    });
    assert_eq!(
        successful_result_summary(&serde_json::to_vec(&child).unwrap()).unwrap(),
        None
    );
    let oversized = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "x".repeat(16_385)
    });
    assert_eq!(
        successful_result_summary(&serde_json::to_vec(&oversized).unwrap()).unwrap(),
        None
    );
}

#[test]
fn oversized_summary_falls_back_to_the_bounded_baseline_projection() {
    let task = task_id();
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "completed"),
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let baseline = terminal_projection(&facts).unwrap();
    let (header, status) =
        terminal_projection_with_summary(&facts, Some(&"x".repeat(14_000))).unwrap();
    assert_eq!(header, baseline.0);
    assert_eq!(status, baseline.1);
    assert!(status.len() <= 16_384);
    let document: serde_json::Value = serde_json::from_slice(&status).unwrap();
    assert_eq!(document["summary"], serde_json::Value::Null);
}

#[test]
fn canonical_summary_projection_requires_the_committed_success_witness() {
    let task = task_id();
    let operation = Id::new("1".repeat(32)).unwrap();
    let attempt = Id::new("2".repeat(32)).unwrap();
    let generation = Id::new("3".repeat(32)).unwrap();
    let request = PreparedRequest {
        operation: operation.clone(),
        session: Id::new("4".repeat(32)).unwrap(),
        reservation: Id::new("5".repeat(32)).unwrap(),
        attempt: attempt.clone(),
        generation: generation.clone(),
        digest: digest(),
        payload: Vec::new(),
    };
    let witness = ResultWitness {
        turn: attempt.clone(),
        digest: digest(),
        source_end: 123,
        success: true,
    };
    let observation = ExecutionObservation {
        result: Some(witness.clone()),
        ..ExecutionObservation::default()
    };
    let evidence = LifecycleEvidence {
        binding: LifecycleBinding {
            task: task.clone(),
            operation,
            attempt,
            generation,
        },
        revision: 2,
        ownership: Snapshot {
            request,
            phase: Phase::SpawnObserved,
            revision: 2,
            cancelled: false,
            owner: None,
            child: None,
        },
        cancel: None,
        observation,
    };
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "completed"),
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let summary = "Exact result text: café 日本語";
    let (header, status) = terminal_projection_with_summary(&facts, Some(summary)).unwrap();
    let event = task_finished_observed(&facts, 7, &evidence.observation).unwrap();
    let validator = CanonicalTerminalSummaryProjection {
        summary,
        result: &witness,
    };
    assert_eq!(
        validator.validate(&evidence, &facts, &header, &status, &event, 7),
        Ok(())
    );

    let mut changed_witness = witness;
    changed_witness.digest = Digest::new("b".repeat(64)).unwrap();
    let mismatched = CanonicalTerminalSummaryProjection {
        summary,
        result: &changed_witness,
    };
    assert!(
        mismatched
            .validate(&evidence, &facts, &header, &status, &event, 7)
            .is_err()
    );
}

fn assert_cancelled_projection_bytes(
    header: &[u8],
    status: &[u8],
    cancel: &CancelIntent,
    summary: &str,
) {
    assert_eq!(
        header, status,
        "header and status are the same canonical bytes"
    );
    let header: serde_json::Value = serde_json::from_slice(header).unwrap();
    let status: serde_json::Value = serde_json::from_slice(status).unwrap();
    let expected_intent = serde_json::json!({
        "sequence": 1,
        "state": "recorded",
        "accepted_at": cancel.accepted_at,
    });
    assert_eq!(header["status"], "cancelled");
    assert_eq!(header["summary"], summary);
    assert_eq!(header["cancel_intent"], expected_intent);
    assert_eq!(status["summary"], summary);
    assert_eq!(status["cancel_intent"], expected_intent);
}

#[test]
fn cancelled_terminal_with_committed_success_witness_keeps_summary_and_intent() {
    let task = task_id();
    let operation = Id::new("1".repeat(32)).unwrap();
    let attempt = Id::new("2".repeat(32)).unwrap();
    let generation = Id::new("3".repeat(32)).unwrap();
    let request = PreparedRequest {
        operation: operation.clone(),
        session: Id::new("4".repeat(32)).unwrap(),
        reservation: Id::new("5".repeat(32)).unwrap(),
        attempt: attempt.clone(),
        generation: generation.clone(),
        digest: digest(),
        payload: Vec::new(),
    };
    let witness = ResultWitness {
        turn: attempt.clone(),
        digest: digest(),
        source_end: 123,
        success: true,
    };
    let cancel = CancelIntent {
        sequence: 1,
        reason: "user_requested".into(),
        accepted_at: "2026-01-10T10:01:00Z".into(),
    };
    let evidence = LifecycleEvidence {
        binding: LifecycleBinding {
            task: task.clone(),
            operation,
            attempt,
            generation,
        },
        revision: 3,
        ownership: Snapshot {
            request,
            phase: Phase::SpawnObserved,
            revision: 3,
            cancelled: true,
            owner: None,
            child: None,
        },
        cancel: Some(cancel.clone()),
        observation: ExecutionObservation {
            result: Some(witness.clone()),
            ..ExecutionObservation::default()
        },
    };
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "cancelled"),
        exit_code: -15,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let summary = "Result observed before cancellation: done";
    let (header, status) =
        terminal_projection_with_intent(&facts, Some(&cancel), Some(summary)).unwrap();
    let event = task_finished_observed(&facts, 7, &evidence.observation).unwrap();
    let validator = CanonicalTerminalSummaryProjection {
        summary,
        result: &witness,
    };
    assert_eq!(
        validator.validate(&evidence, &facts, &header, &status, &event, 7),
        Ok(())
    );
    assert_cancelled_projection_bytes(&header, &status, &cancel, summary);
    let event: serde_json::Value = serde_json::from_slice(&event).unwrap();
    assert_eq!(event["status"], "cancelled");
}

#[test]
fn cancelled_terminal_without_successful_result_witness_has_no_summary() {
    let task = task_id();
    let cancel = CancelIntent {
        sequence: 1,
        reason: "user_requested".into(),
        accepted_at: "2026-01-10T10:01:00Z".into(),
    };
    let facts = TerminalProjectionFacts {
        initial: initial(&task, "cancelled"),
        exit_code: -15,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    let (_, status) = terminal_projection_with_intent(&facts, Some(&cancel), None).unwrap();
    let status: serde_json::Value = serde_json::from_slice(&status).unwrap();
    assert_eq!(status["summary"], serde_json::Value::Null);
    assert_eq!(status["cancel_intent"]["sequence"], 1);
    assert_eq!(status["cancel_intent"]["state"], "recorded");
}
