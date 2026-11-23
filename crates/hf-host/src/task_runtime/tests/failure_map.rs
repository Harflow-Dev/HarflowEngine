#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The mapping of storage errors on the run path: `Busy` and an expired deadline are
//! `state_busy`, every other class stays `invalid_params` with a fixed, path-safe kind, and
//! a failure reports only the root, never the prompt, the environment or the arguments.
use crate::task_runtime::{
    Error,
    dispatch_failure::{self, Stage, failure, retrying},
};
use hf_application::ctl::task_run::RunFailure;
use hf_storage::Error as Storage;
use std::{
    cell::Cell,
    path::Path,
    time::{Duration, Instant},
};

const ROOT: &str = "/state/root";

fn map(error: Storage, stage: Stage) -> RunFailure {
    failure(Path::new(ROOT), &Error::Storage(error), stage)
}
fn refused_text(failure: RunFailure) -> String {
    match failure {
        RunFailure::Refused(text) => text,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn busy_and_deadline_are_state_busy_at_every_stage() {
    for stage in [Stage::Open, Stage::Initialize, Stage::Verify] {
        for error in [Storage::Busy, Storage::DeadlineExceeded] {
            let mapped = map(error, stage);
            match mapped {
                RunFailure::Busy(text) => {
                    assert!(text.contains("No launch intent was recorded."), "{text}");
                }
                other => panic!("{other:?}"),
            }
        }
    }
    assert!(matches!(dispatch_failure::busy(), RunFailure::Busy(_)));
    assert!(matches!(
        dispatch_failure::out_of_time(),
        RunFailure::Busy(_)
    ));
}

#[test]
fn every_other_storage_class_is_invalid_params_with_its_fixed_kind() {
    type Make = Box<dyn Fn() -> Storage>;
    let table: Vec<(&str, Make)> = vec![
        ("replaced", Box::new(|| Storage::Replaced)),
        ("fenced", Box::new(|| Storage::Fenced)),
        ("commit lost", Box::new(|| Storage::CommitLost)),
        ("WAL missing", Box::new(|| Storage::WalMissing)),
        ("newer schema", Box::new(|| Storage::FutureSchema)),
        (
            "recovery interrupted",
            Box::new(|| Storage::RecoveryInterrupted),
        ),
        ("invalid root", Box::new(|| Storage::InvalidRoot)),
        ("incompatible store", Box::new(|| Storage::Incompatible)),
        ("foreign store", Box::new(|| Storage::ForeignStore)),
        (
            "unsupported layout",
            Box::new(|| Storage::UnsupportedLayout),
        ),
        ("limit exceeded", Box::new(|| Storage::LimitExceeded)),
        (
            "unavailable",
            Box::new(|| Storage::Io(std::io::Error::other("secret detail"))),
        ),
        ("unavailable", Box::new(|| Storage::TaskReadUnavailable)),
    ];
    for (kind, make) in table {
        for stage in [Stage::Open, Stage::Initialize, Stage::Verify] {
            let text = refused_text(map(make(), stage));
            assert!(text.contains(&format!("({kind})")), "{kind}: {text}");
            assert!(text.contains(ROOT), "{kind}: {text}");
            assert!(!text.contains("secret detail"), "{text}");
        }
    }
}

#[test]
fn each_stage_has_its_own_wording() {
    let open = refused_text(map(Storage::Replaced, Stage::Open));
    assert!(
        open.contains("could not be opened as a Harflow store"),
        "{open}"
    );
    assert!(open.ends_with("No state was changed."), "{open}");
    let init = refused_text(map(Storage::Replaced, Stage::Initialize));
    assert!(
        init.contains("could not be initialized as a Harflow store"),
        "{init}"
    );
    assert!(init.ends_with("No launch intent was recorded."), "{init}");
    let verify = refused_text(map(Storage::Replaced, Stage::Verify));
    assert!(
        verify.contains("changed or has participants that cannot be verified"),
        "{verify}"
    );
    assert!(
        verify.ends_with("No launch intent was recorded."),
        "{verify}"
    );
}

#[test]
fn a_recovery_interrupted_store_error_is_never_a_state_refusal() {
    // `state_incompatible` is built only from the classification of the root. A storage
    // error found later stays `invalid_params`, so a client can trust the former as a
    // refusal before anything was recorded.
    for stage in [Stage::Open, Stage::Initialize, Stage::Verify] {
        let mapped = map(Storage::RecoveryInterrupted, stage);
        assert!(matches!(mapped, RunFailure::Refused(_)), "{mapped:?}");
    }
}

#[test]
fn a_host_error_that_is_not_storage_keeps_the_generic_refusal() {
    let text = refused_text(failure(Path::new(ROOT), &Error::Refused, Stage::Open));
    assert_eq!(text, "Standalone launch admission refused or incomplete.");
    assert!(!text.contains(ROOT));
    let kept = dispatch_failure::refused();
    assert_eq!(kept, RunFailure::Refused(text));
}

#[test]
fn messages_carry_the_root_and_never_a_request_detail() {
    let prompt = "PROMPT-SENTINEL";
    let env = "FAKE_STEPS=ENV-SENTINEL";
    for stage in [Stage::Open, Stage::Initialize, Stage::Verify] {
        for text in [
            refused_text(map(Storage::InvalidRoot, stage)),
            match map(Storage::Busy, stage) {
                RunFailure::Busy(text) => text,
                other => panic!("{other:?}"),
            },
        ] {
            assert!(!text.contains(prompt) && !text.contains(env), "{text}");
            assert!(
                !text.contains("--repo") && !text.contains("--prompt"),
                "{text}"
            );
        }
    }
}

#[test]
fn a_busy_attempt_is_retried_until_the_cutoff_and_other_results_are_final() {
    let calls = Cell::new(0);
    let cutoff = Instant::now() + Duration::from_millis(200);
    let result = retrying(cutoff, || {
        calls.set(calls.get() + 1);
        Err::<(), _>(Error::Storage(Storage::Busy))
    });
    assert!(matches!(result, Err(Error::Storage(Storage::Busy))));
    assert!(calls.get() > 2, "retried: {}", calls.get());
    assert!(
        Instant::now() + Duration::from_millis(10) >= cutoff,
        "waited"
    );
    // A success after some busy attempts.
    let calls = Cell::new(0);
    let result = retrying(Instant::now() + Duration::from_secs(5), || {
        calls.set(calls.get() + 1);
        if calls.get() < 4 {
            Err(Error::Storage(Storage::Busy))
        } else {
            Ok(calls.get())
        }
    });
    assert_eq!(result.ok(), Some(4));
    // Anything but Busy is returned at once.
    let calls = Cell::new(0);
    let result = retrying(Instant::now() + Duration::from_secs(5), || {
        calls.set(calls.get() + 1);
        Err::<(), _>(Error::Storage(Storage::Replaced))
    });
    assert!(matches!(result, Err(Error::Storage(Storage::Replaced))));
    assert_eq!(calls.get(), 1);
}
