//! Versioned fixture-only idle query/reply bytes; historical encodings are unchanged.
use super::{
    invitation::{Reader, number, text},
    protocol::{envelope, read_envelope},
};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{ownership::Digest, task_lifecycle::ResultWitness, task_runtime::*};
pub(super) fn candidate(out: &mut Vec<u8>, v: &IdleCandidate) -> Result<(), InvalidIntent> {
    if v.open_tasks.len() > 64 || v.open_tasks.windows(2).any(|v| v[0] >= v[1]) {
        return Err(InvalidIntent);
    }
    number(out, v.stdout_end);
    number(out, v.stderr_end);
    text(out, v.result.turn.as_str())?;
    text(out, v.result.digest.as_str())?;
    number(out, v.result.source_end);
    number(out, u64::from(v.result.success));
    number(out, v.open_tasks.len() as u64);
    for id in &v.open_tasks {
        if id.is_empty() {
            return Err(InvalidIntent);
        }
        text(out, id)?;
    }
    Ok(())
}
pub(super) fn read_candidate(r: &mut Reader<'_>) -> Result<IdleCandidate, InvalidIntent> {
    let stdout_end = r.number()?;
    let stderr_end = r.number()?;
    let result = ResultWitness {
        turn: r.id()?,
        digest: Digest::new(r.text()?).map_err(|_| InvalidIntent)?,
        source_end: r.number()?,
        success: match r.number()? {
            0 => false,
            1 => true,
            _ => return Err(InvalidIntent),
        },
    };
    let n = r.number()?;
    if n > 64 {
        return Err(InvalidIntent);
    }
    let mut open_tasks = Vec::new();
    for _ in 0..n {
        open_tasks.push(r.text()?);
    }
    Ok(IdleCandidate {
        stdout_end,
        stderr_end,
        result,
        open_tasks,
    })
}
pub(super) fn encode_operation(
    out: &mut Vec<u8>,
    operation: &WriterOperation,
) -> Result<(), InvalidIntent> {
    match operation {
        WriterOperation::AbortStop {
            request_id,
            frame_digest,
            registered_stdout_end,
            registered_stderr_end,
        } => {
            number(out, 5);
            text(out, request_id)?;
            text(out, frame_digest.as_str())?;
            number(out, *registered_stdout_end);
            number(out, *registered_stderr_end);
        }
        WriterOperation::CheckIdle {
            stdout_end,
            stderr_end,
        } => {
            number(out, 0);
            number(out, *stdout_end);
            number(out, *stderr_end);
        }
        WriterOperation::ConfirmIdle(v) => {
            number(out, 1);
            candidate(out, v)?;
        }
        WriterOperation::InputClosed {
            candidate: v,
            cause,
        } => {
            number(out, 2);
            candidate(out, v)?;
            number(
                out,
                match cause {
                    InputCloseCause::Natural => 0,
                    InputCloseCause::IdleCutoff => 1,
                },
            );
        }
        WriterOperation::RegisterStop {
            candidate: v,
            task_id,
            request_id,
            frame_digest,
            frame_len,
        } => {
            number(out, 3);
            candidate(out, v)?;
            text(out, task_id)?;
            text(out, request_id)?;
            text(out, frame_digest.as_str())?;
            number(out, *frame_len);
        }
        WriterOperation::ConfirmStop {
            request_id,
            frame_digest,
            frame_len,
            registered_stdout_end,
        } => {
            number(out, 4);
            text(out, request_id)?;
            text(out, frame_digest.as_str())?;
            number(out, *frame_len);
            number(out, *registered_stdout_end);
        }
        _ => return Err(InvalidIntent),
    }
    Ok(())
}
pub(super) fn decode_operation(r: &mut Reader<'_>) -> Result<WriterOperation, InvalidIntent> {
    Ok(match r.number()? {
        5 => WriterOperation::AbortStop {
            request_id: r.text()?,
            frame_digest: Digest::new(r.text()?).map_err(|_| InvalidIntent)?,
            registered_stdout_end: r.number()?,
            registered_stderr_end: r.number()?,
        },
        3 => WriterOperation::RegisterStop {
            candidate: read_candidate(r)?,
            task_id: r.text()?,
            request_id: r.text()?,
            frame_digest: Digest::new(r.text()?).map_err(|_| InvalidIntent)?,
            frame_len: r.number()?,
        },
        4 => WriterOperation::ConfirmStop {
            request_id: r.text()?,
            frame_digest: Digest::new(r.text()?).map_err(|_| InvalidIntent)?,
            frame_len: r.number()?,
            registered_stdout_end: r.number()?,
        },
        0 => WriterOperation::CheckIdle {
            stdout_end: r.number()?,
            stderr_end: r.number()?,
        },
        1 => WriterOperation::ConfirmIdle(read_candidate(r)?),
        2 => WriterOperation::InputClosed {
            candidate: read_candidate(r)?,
            cause: match r.number()? {
                0 => InputCloseCause::Natural,
                1 => InputCloseCause::IdleCutoff,
                _ => return Err(InvalidIntent),
            },
        },
        _ => return Err(InvalidIntent),
    })
}
pub fn encode_idle_reply(v: &IdleReply) -> Result<Vec<u8>, InvalidIntent> {
    let ack = &v.acknowledgement;
    if ack.terminal
        || ack.close_input
        || ack.source_binding.is_none()
        || !matches!(
            (ack.outcome, &v.candidate),
            (WriterOutcome::IdleEligible, Some(_))
                | (
                    WriterOutcome::IdleIneligible | WriterOutcome::InputCloseRecorded,
                    None
                )
        )
    {
        return Err(InvalidIntent);
    }
    let mut out = b"HFTJ\x01".to_vec();
    envelope(&mut out, &ack.envelope)?;
    number(&mut out, ack.stdout_end);
    number(&mut out, ack.stderr_end);
    text(
        &mut out,
        ack.source_binding.as_ref().ok_or(InvalidIntent)?.as_str(),
    )?;
    number(
        &mut out,
        match ack.outcome {
            WriterOutcome::IdleEligible => 0,
            WriterOutcome::IdleIneligible => 1,
            WriterOutcome::InputCloseRecorded => 2,
            _ => return Err(InvalidIntent),
        },
    );
    if let Some(v) = &v.candidate {
        candidate(&mut out, v)?;
    }
    super::protocol::finish(out)
}
pub fn decode_idle_reply(bytes: &[u8]) -> Result<IdleReply, InvalidIntent> {
    if bytes.len() > 24576 {
        return Err(InvalidIntent);
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(5)? != b"HFTJ\x01" {
        return Err(InvalidIntent);
    }
    let envelope = read_envelope(&mut r)?;
    let stdout_end = r.number()?;
    let stderr_end = r.number()?;
    let source_binding = Some(Digest::new(r.text()?).map_err(|_| InvalidIntent)?);
    let outcome = match r.number()? {
        0 => WriterOutcome::IdleEligible,
        1 => WriterOutcome::IdleIneligible,
        2 => WriterOutcome::InputCloseRecorded,
        _ => return Err(InvalidIntent),
    };
    let candidate = if outcome == WriterOutcome::IdleEligible {
        Some(read_candidate(&mut r)?)
    } else {
        None
    };
    let value = IdleReply {
        acknowledgement: WriterAcknowledgement {
            outcome,
            envelope,
            stdout_end,
            stderr_end,
            source_binding,
            close_input: false,
            terminal: false,
        },
        candidate,
    };
    if r.at != bytes.len() || encode_idle_reply(&value)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(value)
}
