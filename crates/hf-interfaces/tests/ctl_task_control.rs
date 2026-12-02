#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Public argv grammar and dispatch documents for cancel and resume.
use hf_application::ctl::{
    task_control::{CancelReply, ControlFailure, ControlTarget},
    task_reads::{Candidate, ReadError, Resolution, StoreFailure, UnknownReason},
};
use hf_domain::{
    ctl::{
        identity::HostIdentity,
        inspect::{InspectReason, InspectStatus, StateInspection},
        state_root::{InvalidStateRoot, StateRoot},
    },
    ownership::Id,
    task_lifecycle::{CancelIntent, CancelRequest, CancelRequestOutcome, LifecycleBinding},
    task_read::TaskId,
};
use hf_interfaces::ctl::{
    cli::{Parsed, parse_ctl},
    dispatch::{CtlServices, Outcome, dispatch},
};
use serde_json::{Value, json};
use std::{cell::RefCell, path::PathBuf};

const TASK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AT: &str = "2026-11-20T10:00:00Z";
const FIXTURE_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/contracts-v1/cancel-intent"
);
const PROVENANCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/provenance/contracts-v1-cancel-intent.json"
);

struct Services {
    cancel: Result<CancelReply, ControlFailure>,
    resume: Result<(), ControlFailure>,
    resume_call: RefCell<Option<(String, Option<String>)>>,
}

impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized("/workspace/state".into()))
    }

    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust("macos", "aarch64")
    }

    fn inspect(&self, root: &StateRoot) -> StateInspection {
        StateInspection::new(
            root,
            InspectStatus::Ready,
            InspectReason::Compatible,
            vec![],
        )
    }

    fn store_reads_supported(&self) -> bool {
        true
    }

    fn cancel_task(&self, _: &StateRoot, _: &str) -> Result<CancelReply, ControlFailure> {
        self.cancel.clone()
    }

    fn resume_task(
        &self,
        _: &StateRoot,
        task: &str,
        text: Option<&str>,
    ) -> Result<(), ControlFailure> {
        *self.resume_call.borrow_mut() = Some((task.into(), text.map(str::to_owned)));
        self.resume.clone()
    }
}

fn services(cancel: Result<CancelReply, ControlFailure>) -> Services {
    Services {
        cancel,
        resume: Err(ControlFailure::InvalidParams(
            "Resume is unavailable in this checkpoint.".into(),
        )),
        resume_call: RefCell::new(None),
    }
}

fn target(resolved_from: Option<&str>) -> ControlTarget {
    ControlTarget {
        id: TaskId::new(TASK.into()).unwrap(),
        resolved_from: resolved_from.map(str::to_owned),
        process: None,
    }
}

fn request(at: &str) -> CancelRequest {
    let id = |value: &str| Id::new(value.repeat(32)).unwrap();
    CancelRequest {
        binding: LifecycleBinding {
            task: TaskId::new(TASK.into()).unwrap(),
            operation: id("b"),
            attempt: id("c"),
            generation: id("d"),
        },
        reason: "user_requested".into(),
        requested_at: at.into(),
    }
}

fn reply(outcome: CancelRequestOutcome, resolved_from: Option<&str>) -> CancelReply {
    CancelReply {
        target: target(resolved_from),
        outcome,
        observed_at: AT.into(),
        reporting: None,
    }
}

fn outcome(result: Result<CancelReply, ControlFailure>) -> Outcome {
    dispatch(&args(&["cancel", TASK, "--json"]), &services(result))
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).into()).collect()
}

fn fixture(name: &str) -> Value {
    serde_json::from_slice::<Value>(&std::fs::read(PathBuf::from(FIXTURE_DIR).join(name)).unwrap())
        .unwrap()
}

fn metadata(name: &str) -> Value {
    serde_json::from_slice::<Value>(&std::fs::read(PROVENANCE).unwrap()).unwrap()["files"][name]
        .clone()
}

fn normalize_versions(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, item) in fields.iter_mut() {
                if key == "product_version" || key == "engine_version" {
                    *item = json!("0.0.14");
                } else {
                    normalize_versions(item);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(normalize_versions),
        _ => (),
    }
}

fn assert_fixture(name: &str, result: Outcome) {
    let expected = fixture(name);
    let metadata = metadata(name);
    assert_eq!(result.code, metadata["exit_code"].as_i64().unwrap() as i32);
    let mut actual: Value = serde_json::from_str(&result.stdout).unwrap();
    let mut expected = expected;
    normalize_versions(&mut actual);
    normalize_versions(&mut expected);
    assert_eq!(actual, expected, "fixture {name}");
    let stderr = expected["error"]["message"]
        .as_str()
        .map(|message| format!("harflow-ctl: error: {message}\n"))
        .unwrap_or_default();
    assert_eq!(result.stderr, stderr, "Python stderr parity for {name}");
}

#[test]
fn cancel_outcomes_match_positive_supplemental_fixtures() {
    let cases = [
        (
            "ctl-task-cancel-intent-requested.json",
            CancelRequestOutcome::Requested(request(AT)),
            None,
        ),
        (
            "ctl-task-cancel-intent-already-requested.json",
            CancelRequestOutcome::AlreadyRequested(request(AT)),
            None,
        ),
        (
            "ctl-task-cancel-intent-recorded-after-settlement.json",
            CancelRequestOutcome::Recorded {
                intent: CancelIntent {
                    sequence: 1,
                    reason: "user_requested".into(),
                    accepted_at: AT.into(),
                },
                status: "cancelled".into(),
            },
            None,
        ),
        (
            "ctl-task-cancel-intent-already-terminal.json",
            CancelRequestOutcome::AlreadyTerminal {
                status: "failed".into(),
            },
            None,
        ),
        (
            "ctl-task-cancel-intent-request-lost-to-natural-exit.json",
            CancelRequestOutcome::AlreadyTerminal {
                status: "completed".into(),
            },
            None,
        ),
        (
            "ctl-task-cancel-intent-prefix-resolved.json",
            CancelRequestOutcome::Requested(request(AT)),
            Some("aaaaaaaa"),
        ),
    ];
    for (name, cancel, resolved_from) in cases {
        assert_fixture(name, outcome(Ok(reply(cancel, resolved_from))));
    }
}

#[test]
fn cancel_error_documents_match_vendored_refusal_and_storage_fixtures() {
    let unknown = ReadError::Resolution(Resolution::Unknown {
        input: TASK.into(),
        reason: None,
    });
    assert_fixture(
        "ctl-task-cancel-intent-error-unknown-task.json",
        outcome(Err(unknown.into())),
    );
    assert_fixture(
        "ctl-task-cancel-intent-error-unknown-task.json",
        outcome(Ok(reply(CancelRequestOutcome::UnknownTask, None))),
    );
    assert_fixture(
        "ctl-task-cancel-intent-unknown-storage.json",
        outcome(Err(ControlFailure::Unknown(
            "Cancel request commit outcome is unknown. Retrying cancel is safe.".into(),
        ))),
    );
    assert_fixture(
        "ctl-task-cancel-intent-error-ambiguous-prefix.json",
        outcome(Err(ReadError::Resolution(Resolution::Ambiguous {
            input: "aaaaaaaa".into(),
            candidates: vec![
                candidate(TASK),
                candidate("aaaaaaaabbbbbbbbbbbbbbbbbbbbbbbb"),
            ],
            truncated: false,
        })
        .into())),
    );
    assert_fixture(
        "ctl-task-cancel-intent-error-unavailable-schema.json",
        outcome(Err(ReadError::Store(StoreFailure::Incompatible {
            reason: InspectReason::UnsupportedLayout,
            message: "unsupported store layout".into(),
        })
        .into())),
    );
    assert_fixture(
        "ctl-task-cancel-intent-error-refused-caller.json",
        outcome(Err(ControlFailure::Refused(
            "Caller authority cannot be established: HARFLOW_TASK_ID is set but its authority cannot be verified".into(),
        ))),
    );
}

fn candidate(id: &str) -> Candidate {
    Candidate {
        task_id: id.into(),
        title: None,
        status: "running".into(),
        created_at: AT.into(),
    }
}

#[test]
fn resume_resolution_errors_keep_python_codes_and_empty_text_is_structured() {
    let cases = [
        (
            "task unknown --json",
            Resolution::Unknown {
                input: "unknown".into(),
                reason: None,
            },
            "invalid_params",
            Some("unknown_task"),
            None,
        ),
        (
            "aaaaaaaa --json",
            Resolution::Ambiguous {
                input: "aaaaaaaa".into(),
                candidates: vec![
                    candidate(TASK),
                    candidate("aaaaaaaabbbbbbbbbbbbbbbbbbbbbbbb"),
                ],
                truncated: false,
            },
            "ambiguous_task_id",
            Some("ambiguous_task_id"),
            None,
        ),
        (
            "a --json",
            Resolution::Unknown {
                input: "a".into(),
                reason: Some(UnknownReason::PrefixTooShort),
            },
            "invalid_params",
            Some("unknown_task"),
            Some("prefix_too_short"),
        ),
    ];
    for (suffix, resolution, code, data_code, data_reason) in cases {
        let mut invocation = vec!["resume".to_owned()];
        invocation.extend(suffix.split_whitespace().map(str::to_owned));
        let service = services(Err(ControlFailure::InvalidParams("unused".into())));
        let service = Services {
            resume: Err(ReadError::Resolution(resolution).into()),
            ..service
        };
        let out = dispatch(&invocation, &service);
        assert_eq!(out.code, 1);
        let document: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(document["error"]["code"], code);
        assert_eq!(document["error"]["data"]["code"], data_code.unwrap());
        if let Some(reason) = data_reason {
            assert_eq!(document["error"]["data"]["reason"], reason);
        }
        assert!(out.stderr.starts_with("harflow-ctl: error: "));
    }

    let service = Services {
        resume: Err(ControlFailure::InvalidParams(
            "text must be a non-empty string when provided".into(),
        )),
        ..services(Err(ControlFailure::InvalidParams("unused".into())))
    };
    let out = dispatch(&args(&["resume", TASK, " ", "--json"]), &service);
    assert_eq!(out.code, 1);
    assert_eq!(
        service.resume_call.borrow().as_ref().unwrap().1.as_deref(),
        Some(" ")
    );
    let document: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(document["error"]["code"], "invalid_params");
}

#[test]
fn malformed_resume_flags_and_auth_refusals_are_visible_and_byte_identical() {
    let service = services(Err(ControlFailure::InvalidParams("unused".into())));
    for argv in [
        args(&["resume", TASK, "--unknown", "--json"]),
        args(&["resume", TASK, "one", "two", "--json"]),
    ] {
        assert_eq!(dispatch(&argv, &service).code, 2);
    }

    let refused = || {
        services(Err(ControlFailure::Refused(
            "Caller authority cannot be established: HARFLOW_TASK_ID is set but its authority cannot be verified".into(),
        )))
    };
    let known = dispatch(&args(&["cancel", TASK, "--json"]), &refused());
    let unknown = dispatch(&args(&["cancel", "missing-task", "--json"]), &refused());
    assert_eq!((known.code, unknown.code), (1, 1));
    assert_eq!(known.stdout.as_bytes(), unknown.stdout.as_bytes());
    assert_eq!(known.stderr.as_bytes(), unknown.stderr.as_bytes());
}

#[test]
fn cancel_and_resume_argv_shapes_are_preserved() {
    assert!(matches!(
        parse_ctl(&args(&["cancel", "task-123", "--json"]), true),
        Ok(Parsed::Cancel { json: true, .. })
    ));
    assert!(parse_ctl(&args(&["cancel", "--json"]), true).is_err());
    assert_eq!(
        parse_ctl(
            &args(&["resume", "task-123", "continue here", "--json"]),
            true
        )
        .unwrap(),
        Parsed::Resume {
            json: true,
            task_id: "task-123".into(),
            text: Some("continue here".into())
        }
    );
}
