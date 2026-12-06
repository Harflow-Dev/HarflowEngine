//! Exact fence, frontier and permit validation for fixture idle controls.
use super::serial_case;
use crate::task_runtime::{Error, owner_idle::validate_idle_reply, writer_idle::record_idle_close};
use hf_domain::{
    ownership::{Digest, Id, OwnerClaim},
    process::ProcessIdentity,
    task_lifecycle::{LifecycleBinding, ResultWitness},
    task_read::TaskId,
    task_runtime::{
        IdleCandidate, IdleReply, InputCloseCause, WriterAcknowledgement, WriterCommand,
        WriterEnvelope, WriterOperation, WriterOutcome,
    },
};

fn id(byte: u8) -> Id {
    Id::new(format!("{byte:032x}")).unwrap()
}

fn process(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(
        pid,
        1_768_000_010,
        u64::from(pid),
        "01234567-89ab-cdef-0123-456789abcdef".into(),
    )
    .unwrap()
}

fn envelope(revision: u64, ownership_revision: u64, owner_pid: u32) -> WriterEnvelope {
    WriterEnvelope {
        binding: LifecycleBinding {
            task: TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap(),
            operation: id(1),
            attempt: id(2),
            generation: id(3),
        },
        owner: OwnerClaim {
            owner: id(4),
            nonce: id(5),
            process: process(owner_pid),
        },
        writer: process(7102),
        revision,
        ownership_revision,
    }
}

fn candidate(stdout_end: u64, stderr_end: u64) -> IdleCandidate {
    IdleCandidate {
        stdout_end,
        stderr_end,
        result: ResultWitness {
            turn: id(6),
            digest: Digest::new("a".repeat(64)).unwrap(),
            source_end: stdout_end,
            success: true,
        },
        open_tasks: vec!["job-a".into()],
    }
}

fn reply(
    env: WriterEnvelope,
    stdout_end: u64,
    stderr_end: u64,
    source: Option<Digest>,
    outcome: WriterOutcome,
    candidate: Option<IdleCandidate>,
) -> IdleReply {
    IdleReply {
        acknowledgement: WriterAcknowledgement {
            outcome,
            envelope: env,
            stdout_end,
            stderr_end,
            close_input: false,
            terminal: false,
            source_binding: source,
        },
        candidate,
    }
}

fn validate(command: &WriterCommand, value: IdleReply) -> Result<Option<IdleCandidate>, Error> {
    validate_idle_reply(
        command,
        value,
        100,
        12,
        &Some(Digest::new("b".repeat(64)).unwrap()),
    )
}

fn assert_refused(command: &WriterCommand, valid: &IdleReply, mutate: impl FnOnce(&mut IdleReply)) {
    let mut invalid = valid.clone();
    mutate(&mut invalid);
    assert!(validate(command, invalid).is_err());
}

#[test]
fn owner_idle_reply_refuses_changed_envelope_source_and_ack_frontier() {
    let _serial = serial_case();
    let original = envelope(7, 6, 7101);
    let candidate = candidate(100, 12);
    let command = WriterCommand {
        envelope: original.clone(),
        operation: WriterOperation::ConfirmIdle(candidate.clone()),
    };
    let good = reply(
        original.clone(),
        100,
        12,
        Some(Digest::new("b".repeat(64)).unwrap()),
        WriterOutcome::IdleEligible,
        Some(candidate.clone()),
    );
    assert_eq!(validate(&command, good.clone()).unwrap(), Some(candidate));
    assert_refused(&command, &good, |value| {
        value.acknowledgement.envelope.revision += 1
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.envelope.owner.process = process(7199)
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.stdout_end += 1
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.stderr_end += 1
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.source_binding = Some(Digest::new("c".repeat(64)).unwrap())
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.close_input = true
    });
    assert_refused(&command, &good, |value| {
        value.acknowledgement.terminal = true
    });
}

#[test]
fn owner_idle_reply_refuses_candidate_offset_and_operation_disagreement() {
    let _serial = serial_case();
    let original = envelope(7, 6, 7101);
    let candidate = candidate(100, 12);
    let command = WriterCommand {
        envelope: original.clone(),
        operation: WriterOperation::ConfirmIdle(candidate.clone()),
    };
    let mut offset_mismatch = candidate.clone();
    offset_mismatch.stderr_end += 1;
    let invalid = reply(
        original.clone(),
        100,
        12,
        Some(Digest::new("b".repeat(64)).unwrap()),
        WriterOutcome::IdleEligible,
        Some(offset_mismatch),
    );
    assert!(validate(&command, invalid).is_err());

    let wrong_operation = reply(
        original,
        100,
        12,
        Some(Digest::new("b".repeat(64)).unwrap()),
        WriterOutcome::InputCloseRecorded,
        None,
    );
    assert!(validate(&command, wrong_operation).is_err());
}

#[test]
fn writer_idle_permit_is_consumed_only_by_its_exact_envelope_and_candidate() {
    let _serial = serial_case();
    let initial = envelope(7, 6, 7101);
    let candidate = candidate(100, 12);
    let permit = (initial.clone(), candidate.clone());
    let mut recorded_cause = None;

    for next in [envelope(8, 7, 7101), envelope(7, 6, 7199)] {
        let mut retained = Some(permit.clone());
        assert!(
            record_idle_close(
                &mut retained,
                &mut recorded_cause,
                &next,
                &candidate,
                InputCloseCause::IdleCutoff,
            )
            .is_err()
        );
        assert_eq!(retained, Some(permit.clone()));
        assert_eq!(recorded_cause, None);
    }
    let mut wrong_candidate = candidate.clone();
    wrong_candidate.stdout_end += 1;
    let mut retained = Some(permit.clone());
    assert!(
        record_idle_close(
            &mut retained,
            &mut recorded_cause,
            &initial,
            &wrong_candidate,
            InputCloseCause::IdleCutoff,
        )
        .is_err()
    );
    assert_eq!(retained, Some(permit.clone()));

    assert!(
        record_idle_close(
            &mut retained,
            &mut recorded_cause,
            &initial,
            &candidate,
            InputCloseCause::IdleCutoff,
        )
        .is_ok()
    );
    assert_eq!(retained, None);
    assert_eq!(recorded_cause, Some(InputCloseCause::IdleCutoff));
    assert!(
        record_idle_close(
            &mut retained,
            &mut recorded_cause,
            &initial,
            &candidate,
            InputCloseCause::IdleCutoff,
        )
        .is_err()
    );
}
