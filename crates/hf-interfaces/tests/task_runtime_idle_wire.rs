#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Exact private idle command and reply wire contracts.
use hf_application::task_runtime::InvalidIntent;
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
use hf_interfaces::task_runtime::{
    decode_idle_reply, decode_writer_ack, decode_writer_command, encode_idle_reply,
    encode_writer_ack, encode_writer_command,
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

fn envelope() -> WriterEnvelope {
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
            process: process(7101),
        },
        writer: process(7102),
        revision: 7,
        ownership_revision: 6,
    }
}

fn candidate(open_tasks: Vec<String>) -> IdleCandidate {
    IdleCandidate {
        stdout_end: 101,
        stderr_end: 9,
        result: ResultWitness {
            turn: id(6),
            digest: Digest::new("a".repeat(64)).unwrap(),
            source_end: 101,
            success: true,
        },
        open_tasks,
    }
}

fn command(operation: WriterOperation) -> WriterCommand {
    WriterCommand {
        envelope: envelope(),
        operation,
    }
}

fn candidate_offset() -> usize {
    let base = encode_writer_command(&command(WriterOperation::PollCancel))
        .unwrap()
        .len()
        - 8;
    base + 8
}

fn open_task_count_offset() -> usize {
    // Two ends, turn text, digest text, source end and success precede the count.
    candidate_offset() + 16 + 36 + 68 + 8 + 8
}

fn first_task_text_length_offset() -> usize {
    open_task_count_offset() + 8
}

fn reply(outcome: WriterOutcome, candidate: Option<IdleCandidate>) -> IdleReply {
    let (stdout_end, stderr_end) = candidate
        .as_ref()
        .map_or((101, 9), |v| (v.stdout_end, v.stderr_end));
    IdleReply {
        acknowledgement: WriterAcknowledgement {
            outcome,
            envelope: envelope(),
            stdout_end,
            stderr_end,
            close_input: false,
            terminal: false,
            source_binding: Some(Digest::new("b".repeat(64)).unwrap()),
        },
        candidate,
    }
}

#[test]
fn each_idle_command_and_reply_has_an_exact_roundtrip_and_zero_revision_delta() {
    let open = candidate(vec!["job-a".into()]);
    let operations = [
        WriterOperation::CheckIdle {
            stdout_end: 101,
            stderr_end: 9,
        },
        WriterOperation::ConfirmIdle(open.clone()),
        WriterOperation::InputClosed {
            candidate: open.clone(),
            cause: InputCloseCause::IdleCutoff,
        },
    ];
    for operation in operations {
        let value = command(operation.clone());
        let bytes = encode_writer_command(&value).unwrap();
        assert_eq!(decode_writer_command(&bytes).unwrap(), value);
        match operation {
            WriterOperation::InputClosed { .. } => {
                assert_eq!(
                    operation.revision_delta(WriterOutcome::InputCloseRecorded),
                    Some((0, 0))
                );
                assert_eq!(operation.revision_delta(WriterOutcome::IdleEligible), None);
            }
            _ => {
                assert_eq!(
                    operation.revision_delta(WriterOutcome::IdleEligible),
                    Some((0, 0))
                );
                assert_eq!(
                    operation.revision_delta(WriterOutcome::IdleIneligible),
                    Some((0, 0))
                );
                assert_eq!(
                    operation.revision_delta(WriterOutcome::InputCloseRecorded),
                    None
                );
            }
        }
        assert_eq!(operation.revision_delta(WriterOutcome::Plain), None);
    }
    for value in [
        reply(WriterOutcome::IdleEligible, Some(open.clone())),
        reply(WriterOutcome::IdleIneligible, None),
        reply(WriterOutcome::InputCloseRecorded, None),
    ] {
        let bytes = encode_idle_reply(&value).unwrap();
        assert_eq!(decode_idle_reply(&bytes).unwrap(), value);
    }
}

#[test]
fn idle_wire_rejects_stale_versions_unknown_opcodes_causes_and_trailing_bytes() {
    let value = command(WriterOperation::CheckIdle {
        stdout_end: 101,
        stderr_end: 9,
    });
    let mut bytes = encode_writer_command(&value).unwrap();
    bytes[..5].copy_from_slice(b"HFTQ\x01");
    assert_eq!(decode_writer_command(&bytes), Err(InvalidIntent));

    let mut unknown_opcode = encode_writer_command(&value).unwrap();
    let opcode = unknown_opcode.len() - 24;
    unknown_opcode[opcode..opcode + 8].copy_from_slice(&3_u64.to_be_bytes());
    assert_eq!(decode_writer_command(&unknown_opcode), Err(InvalidIntent));

    let closed = command(WriterOperation::InputClosed {
        candidate: candidate(vec!["job-a".into()]),
        cause: InputCloseCause::Natural,
    });
    let mut unknown_cause = encode_writer_command(&closed).unwrap();
    let last = unknown_cause.len() - 8;
    unknown_cause[last..].copy_from_slice(&2_u64.to_be_bytes());
    assert_eq!(decode_writer_command(&unknown_cause), Err(InvalidIntent));

    let mut trailing = encode_writer_command(&value).unwrap();
    trailing.push(0);
    assert_eq!(decode_writer_command(&trailing), Err(InvalidIntent));
    let mut bad_reply = encode_idle_reply(&reply(WriterOutcome::IdleIneligible, None)).unwrap();
    bad_reply[..5].copy_from_slice(b"HFTJ\x00");
    assert_eq!(decode_idle_reply(&bad_reply), Err(InvalidIntent));
}

#[test]
fn candidate_task_inventory_rejects_empty_unsorted_duplicate_and_over_cap_ids() {
    for tasks in [
        vec![String::new()],
        vec!["job-b".into(), "job-a".into()],
        vec!["job-a".into(), "job-a".into()],
        (0..65).map(|i| format!("job-{i:02}")).collect(),
    ] {
        let value = command(WriterOperation::ConfirmIdle(candidate(tasks)));
        assert_eq!(encode_writer_command(&value), Err(InvalidIntent));
    }

    let valid = command(WriterOperation::ConfirmIdle(candidate(vec![
        "a".into(),
        "b".into(),
    ])));
    let mut unsorted = encode_writer_command(&valid).unwrap();
    let first = first_task_text_length_offset() + 4;
    let second = first + 1 + 4;
    unsorted.swap(first, second);
    assert_eq!(decode_writer_command(&unsorted), Err(InvalidIntent));

    let mut duplicate = encode_writer_command(&valid).unwrap();
    duplicate[second] = b'a';
    assert_eq!(decode_writer_command(&duplicate), Err(InvalidIntent));

    let single = command(WriterOperation::ConfirmIdle(candidate(vec!["a".into()])));
    let mut empty = encode_writer_command(&single).unwrap();
    let length = first_task_text_length_offset();
    empty[length..length + 4].copy_from_slice(&0_u32.to_be_bytes());
    empty.remove(length + 4);
    assert_eq!(decode_writer_command(&empty), Err(InvalidIntent));

    let many = command(WriterOperation::ConfirmIdle(candidate(
        (0..64).map(|i| format!("job-{i:02}")).collect(),
    )));
    let mut over_cap = encode_writer_command(&many).unwrap();
    let count = open_task_count_offset();
    over_cap[count..count + 8].copy_from_slice(&65_u64.to_be_bytes());
    assert_eq!(decode_writer_command(&over_cap), Err(InvalidIntent));
}

#[test]
fn idle_reply_requires_outcome_and_candidate_to_agree_and_legacy_ack_refuses_it() {
    let candidate = candidate(vec!["job-a".into()]);
    let modern =
        encode_idle_reply(&reply(WriterOutcome::IdleEligible, Some(candidate.clone()))).unwrap();
    assert_eq!(decode_writer_ack(&modern), Err(InvalidIntent));
    for invalid in [
        reply(WriterOutcome::IdleEligible, None),
        reply(WriterOutcome::IdleIneligible, Some(candidate.clone())),
        reply(WriterOutcome::InputCloseRecorded, Some(candidate.clone())),
    ] {
        assert_eq!(encode_idle_reply(&invalid), Err(InvalidIntent));
    }
    let legacy = WriterAcknowledgement {
        outcome: WriterOutcome::IdleEligible,
        envelope: envelope(),
        stdout_end: candidate.stdout_end,
        stderr_end: candidate.stderr_end,
        close_input: false,
        terminal: false,
        source_binding: Some(Digest::new("b".repeat(64)).unwrap()),
    };
    assert_eq!(encode_writer_ack(&legacy), Err(InvalidIntent));
}
