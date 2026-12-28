#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    ownership::{Digest, Id, OwnerClaim},
    process::{ProcessExit, ProcessIdentity},
    task_lifecycle::LifecycleBinding,
    task_read::TaskId,
    task_runtime::{
        CaptureLoss, NotStarted, ProbeAttestation, SettlementAttestation, Started,
        WriterAcknowledgement, WriterCommand, WriterEnvelope, WriterOperation, WriterOutcome,
    },
};
use hf_interfaces::task_runtime::{
    decode_not_started, decode_started, decode_writer_ack, decode_writer_command,
    encode_not_started, encode_started, encode_writer_ack, encode_writer_command,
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

fn bytes_from_hex(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).unwrap();
            u8::from_str_radix(digits, 16).unwrap()
        })
        .collect()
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

#[test]
fn capture_command_roundtrip_preserves_binding_and_payload_offset() {
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::Capture {
            stderr: true,
            offset: 19,
            bytes: b"captured".to_vec(),
        },
    };
    let bytes = encode_writer_command(&command).unwrap();
    assert_eq!(decode_writer_command(&bytes).unwrap(), command);
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(decode_writer_command(&trailing), Err(InvalidIntent));
}

#[test]
fn poll_cancel_uses_opcode_six_and_roundtrips_without_payload() {
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::PollCancel,
    };
    let bytes = encode_writer_command(&command).unwrap();
    const GOLDEN_HEX: &str = concat!(
        "48465451010000002461616161616161612d616161612d346161612d38616161",
        "2d61616161616161616161616100000020303030303030303030303030303030",
        "3030303030303030303030303030303031000000203030303030303030303030",
        "3030303030303030303030303030303030303030320000002030303030303030",
        "3030303030303030303030303030303030303030303030303300000020303030",
        "3030303030303030303030303030303030303030303030303030303034000000",
        "2030303030303030303030303030303030303030303030303030303030303030",
        "350000000000001bbd0000000069618a0a0000000000001bbd00000024303132",
        "33343536372d383961622d636465662d303132332d3435363738396162636465",
        "660000000000001bbe0000000069618a0a0000000000001bbe00000024303132",
        "33343536372d383961622d636465662d303132332d3435363738396162636465",
        "66000000000000000700000000000000060000000000000006"
    );
    assert_eq!(bytes, bytes_from_hex(GOLDEN_HEX));
    assert_eq!(decode_writer_command(&bytes).unwrap(), command);
    let mut extended = bytes;
    extended.push(0);
    assert_eq!(decode_writer_command(&extended), Err(InvalidIntent));
}

#[test]
fn finish_requires_observed_exit_and_digest_source_binding() {
    let proof = SettlementAttestation {
        child: process(7200),
        exit: ProcessExit::Code(17),
        stdout_end: 31,
        stderr_end: 9,
        input_bytes: 44,
        source_binding: Digest::new("a".repeat(64)).unwrap(),
        capture_loss: CaptureLoss::None,
    };
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::Finish {
            proof: proof.clone(),
            finished_at: "2026-01-10T10:05:00+00:00".into(),
        },
    };
    assert_eq!(
        decode_writer_command(&encode_writer_command(&command).unwrap()).unwrap(),
        command
    );
    let unobserved = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::Finish {
            proof: SettlementAttestation {
                exit: ProcessExit::Unobserved,
                ..proof
            },
            finished_at: "2026-01-10T10:05:00+00:00".into(),
        },
    };
    assert_eq!(encode_writer_command(&unobserved), Err(InvalidIntent));
}

#[test]
fn positive_started_and_acknowledgement_roundtrip_the_source_digest() {
    let binding = envelope();
    let source_binding = Digest::new("b".repeat(64)).unwrap();
    let started = Started {
        envelope: binding.clone(),
        child: process(7300),
        source_binding: source_binding.clone(),
    };
    let started_bytes = encode_started(&started).unwrap();
    assert_eq!(decode_started(&started_bytes).unwrap(), started);
    let ack = WriterAcknowledgement {
        outcome: WriterOutcome::Plain,
        envelope: binding,
        stdout_end: 21,
        stderr_end: 5,
        close_input: true,
        terminal: false,
        source_binding: Some(source_binding),
    };
    let bytes = encode_writer_ack(&ack).unwrap();
    assert_eq!(decode_writer_ack(&bytes).unwrap(), ack);
    const GOLDEN_HEX: &str = concat!(
        "48465441020000002461616161616161612d616161612d346161612d38616161",
        "2d61616161616161616161616100000020303030303030303030303030303030",
        "3030303030303030303030303030303031000000203030303030303030303030",
        "3030303030303030303030303030303030303030320000002030303030303030",
        "3030303030303030303030303030303030303030303030303300000020303030",
        "3030303030303030303030303030303030303030303030303030303034000000",
        "2030303030303030303030303030303030303030303030303030303030303030",
        "350000000000001bbd0000000069618a0a0000000000001bbd00000024303132",
        "33343536372d383961622d636465662d303132332d3435363738396162636465",
        "660000000000001bbe0000000069618a0a0000000000001bbe00000024303132",
        "33343536372d383961622d636465662d303132332d3435363738396162636465",
        "6600000000000000070000000000000006000000000000001500000000000000",
        "0500000000000000010000000000000000000000406262626262626262626262",
        "6262626262626262626262626262626262626262626262626262626262626262",
        "62626262626262626262626262626262626262626200"
    );
    assert_eq!(bytes, bytes_from_hex(GOLDEN_HEX));
    let mut extra = bytes;
    extra.push(0);
    assert_eq!(decode_writer_ack(&extra), Err(InvalidIntent));
}

#[test]
fn acknowledgement_outcome_is_a_required_bounded_trailing_byte() {
    let mut ack = WriterAcknowledgement {
        outcome: WriterOutcome::Plain,
        envelope: envelope(),
        stdout_end: 0,
        stderr_end: 0,
        close_input: false,
        terminal: false,
        source_binding: Some(Digest::new("d".repeat(64)).unwrap()),
    };
    for (outcome, code) in [
        (WriterOutcome::Plain, 0),
        (WriterOutcome::NoRequest, 1),
        (WriterOutcome::Adopted, 2),
        (WriterOutcome::SurvivorSkipped, 3),
    ] {
        ack.outcome = outcome;
        let bytes = encode_writer_ack(&ack).unwrap();
        assert_eq!(bytes.last(), Some(&code));
        assert_eq!(decode_writer_ack(&bytes).unwrap(), ack);
        assert_eq!(
            decode_writer_ack(&bytes[..bytes.len() - 1]),
            Err(InvalidIntent)
        );
    }
    let mut unknown = encode_writer_ack(&ack).unwrap();
    *unknown.last_mut().unwrap() = 8;
    assert_eq!(decode_writer_ack(&unknown), Err(InvalidIntent));
    let mut old_magic = encode_writer_ack(&ack).unwrap();
    old_magic[..5].copy_from_slice(b"HFTA\x01");
    assert_eq!(decode_writer_ack(&old_magic), Err(InvalidIntent));
}

#[test]
fn survivor_evidence_command_uses_bounded_opcode_seven_and_roundtrips() {
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::SurvivorEvidence(b"proof".to_vec()),
    };
    let bytes = encode_writer_command(&command).unwrap();
    let payload = bytes
        .windows(5)
        .position(|window| window == b"proof")
        .unwrap();
    assert_eq!(&bytes[payload - 16..payload - 8], &7_u64.to_be_bytes());
    assert_eq!(&bytes[payload - 8..payload], &5_u64.to_be_bytes());
    assert_eq!(decode_writer_command(&bytes).unwrap(), command);

    let oversized = WriterCommand {
        operation: WriterOperation::SurvivorEvidence(vec![b'x'; 16_001]),
        ..command
    };
    assert_eq!(encode_writer_command(&oversized), Err(InvalidIntent));
}

#[test]
fn empty_or_oversized_capture_and_zero_revision_are_refused() {
    for bytes in [Vec::new(), vec![b'x'; 16_385]] {
        let command = WriterCommand {
            envelope: envelope(),
            operation: WriterOperation::Capture {
                stderr: false,
                offset: 0,
                bytes,
            },
        };
        assert_eq!(encode_writer_command(&command), Err(InvalidIntent));
    }
    let mut invalid = envelope();
    invalid.revision = 0;
    let command = WriterCommand {
        envelope: invalid,
        operation: WriterOperation::Spawn {
            child: process(7400),
            started_at: "2026-01-10T10:00:00+00:00".into(),
        },
    };
    assert_eq!(encode_writer_command(&command), Err(InvalidIntent));
}

#[test]
fn unsupported_version_not_started_proof_is_typed_bounded_and_roundtrips() {
    let proof = ProbeAttestation {
        child: process(7500),
        exit: ProcessExit::Code(0),
        backend_digest: Digest::new("c".repeat(64)).unwrap(),
        stdout_bytes: 20,
        stderr_bytes: 0,
    };
    let receipt = NotStarted {
        envelope: envelope(),
        reason: "unsupported_version".into(),
        proof: proof.clone(),
    };
    let bytes = encode_not_started(&receipt).unwrap();
    assert_eq!(decode_not_started(&bytes).unwrap(), receipt);
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::NotStarted {
            proof: proof.clone(),
            reason: "unsupported_version".into(),
        },
    };
    assert_eq!(
        decode_writer_command(&encode_writer_command(&command).unwrap()).unwrap(),
        command
    );

    // Empty output can still be a settled probe with an unsupported version response.
    // The decoded envelope is evidence data only; it does not grant no-agent authority.
    let empty_output = NotStarted {
        envelope: envelope(),
        reason: "unsupported_version".into(),
        proof: ProbeAttestation {
            stdout_bytes: 0,
            ..proof.clone()
        },
    };
    let empty_bytes = encode_not_started(&empty_output).unwrap();
    assert_eq!(decode_not_started(&empty_bytes).unwrap(), empty_output);

    for invalid in [
        ProbeAttestation {
            exit: ProcessExit::Code(1),
            ..proof.clone()
        },
        ProbeAttestation {
            stdout_bytes: 4097,
            ..proof.clone()
        },
        ProbeAttestation {
            stderr_bytes: 4097,
            ..proof
        },
    ] {
        assert_eq!(
            encode_not_started(&NotStarted {
                envelope: envelope(),
                reason: "unsupported_version".into(),
                proof: invalid,
            }),
            Err(InvalidIntent)
        );
    }
}

#[test]
fn poll_cancel_outcomes_define_exact_revision_deltas() {
    let poll = WriterOperation::PollCancel;
    assert_eq!(poll.revision_delta(WriterOutcome::NoRequest), Some((0, 0)));
    assert_eq!(poll.revision_delta(WriterOutcome::Adopted), Some((1, 1)));
    assert_eq!(poll.revision_delta(WriterOutcome::Plain), None);
}

#[test]
fn non_poll_operations_reject_poll_outcomes() {
    let capture = WriterOperation::Capture {
        stderr: false,
        offset: 0,
        bytes: b"x".to_vec(),
    };
    assert_eq!(capture.revision_delta(WriterOutcome::Plain), Some((1, 0)));
    assert_eq!(capture.revision_delta(WriterOutcome::NoRequest), None);
    assert_eq!(capture.revision_delta(WriterOutcome::Adopted), None);
}

#[test]
fn survivor_evidence_allows_only_zero_delta_plain_or_skipped_acknowledgements() {
    let evidence = WriterOperation::SurvivorEvidence(b"archive".to_vec());
    assert_eq!(evidence.revision_delta(WriterOutcome::Plain), Some((0, 0)));
    assert_eq!(
        evidence.revision_delta(WriterOutcome::SurvivorSkipped),
        Some((0, 0))
    );
    assert_eq!(evidence.revision_delta(WriterOutcome::NoRequest), None);
    assert_eq!(evidence.revision_delta(WriterOutcome::Adopted), None);
}

#[test]
fn finish_wire_rejects_unknown_exit_subcode() {
    let command = WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::Finish {
            proof: SettlementAttestation {
                child: process(7401),
                exit: ProcessExit::Code(0),
                stdout_end: 0,
                stderr_end: 0,
                input_bytes: 0,
                source_binding: Digest::new("a".repeat(64)).unwrap(),
                capture_loss: CaptureLoss::None,
            },
            finished_at: "2026-11-20T10:07:00Z".into(),
        },
    };
    let mut bytes = encode_writer_command(&command).unwrap();
    let poll = encode_writer_command(&WriterCommand {
        envelope: envelope(),
        operation: WriterOperation::PollCancel,
    })
    .unwrap();
    let opcode_start = poll.len() - 8;
    assert_eq!(
        &bytes[opcode_start..opcode_start + 8],
        &2u64.to_be_bytes(),
        "the top-level operation remains Finish"
    );
    let exit_kind_start = opcode_start + 8 + 64;
    bytes[exit_kind_start..exit_kind_start + 8].copy_from_slice(&6u64.to_be_bytes());
    assert_eq!(decode_writer_command(&bytes), Err(InvalidIntent));
}

#[test]
fn finish_rejects_cancel_poll_outcome_subcodes() {
    let finish = WriterOperation::Finish {
        proof: SettlementAttestation {
            child: process(7401),
            exit: ProcessExit::Code(0),
            stdout_end: 0,
            stderr_end: 0,
            input_bytes: 0,
            source_binding: Digest::new("a".repeat(64)).unwrap(),
            capture_loss: CaptureLoss::None,
        },
        finished_at: "2026-11-20T10:07:00Z".into(),
    };
    assert_eq!(finish.revision_delta(WriterOutcome::Plain), Some((1, 0)));
    assert_eq!(finish.revision_delta(WriterOutcome::NoRequest), None);
    assert_eq!(finish.revision_delta(WriterOutcome::Adopted), None);
}
