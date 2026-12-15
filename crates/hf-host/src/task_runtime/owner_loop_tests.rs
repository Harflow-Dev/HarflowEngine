#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::exchange_capture_batch;
use crate::task_runtime::Error;
use hf_domain::{
    ownership::{Fence, Id, OwnerClaim},
    task_runtime::WriterOperation,
};
use hf_platform::process::{CaptureBatch, CaptureOrigin};

fn origin() -> CaptureOrigin {
    let child = hf_domain::process::ProcessIdentity::new(
        2,
        1,
        0,
        "123e4567-e89b-42d3-a456-426614174000".into(),
    )
    .unwrap();
    let owner = OwnerClaim {
        owner: Id::new("1".repeat(32)).unwrap(),
        nonce: Id::new("2".repeat(32)).unwrap(),
        process: child.clone(),
    };
    CaptureOrigin {
        fence: Fence {
            operation: Id::new("1".repeat(32)).unwrap(),
            generation: Id::new("3".repeat(32)).unwrap(),
            attempt: Id::new("4".repeat(32)).unwrap(),
            owner,
            revision: 1,
        },
        child,
    }
}

fn batch() -> CaptureBatch {
    CaptureBatch {
        origin: origin(),
        stdout: b"stdout".to_vec(),
        stderr: b"stderr".to_vec(),
    }
}

#[test]
fn combined_capture_batch_exchanges_stdout_before_stderr_with_each_offset() {
    let mut operations = Vec::new();
    exchange_capture_batch(batch(), 11, 19, |operation| {
        operations.push(operation);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        operations,
        [
            WriterOperation::Capture {
                stderr: false,
                offset: 11,
                bytes: b"stdout".to_vec(),
            },
            WriterOperation::Capture {
                stderr: true,
                offset: 19,
                bytes: b"stderr".to_vec(),
            },
        ]
    );
}

#[test]
fn combined_capture_batch_stops_after_stdout_exchange_refusal() {
    let mut operations = Vec::new();
    assert!(matches!(
        exchange_capture_batch(batch(), 11, 19, |operation| {
            operations.push(operation);
            Err(Error::Refused)
        }),
        Err(Error::Refused)
    ));
    assert_eq!(
        operations,
        [WriterOperation::Capture {
            stderr: false,
            offset: 11,
            bytes: b"stdout".to_vec(),
        }]
    );
}
