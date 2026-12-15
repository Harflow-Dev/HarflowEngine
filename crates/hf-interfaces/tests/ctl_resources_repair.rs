#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The resource repair refusal is independent of platform read ports.
use hf_domain::ctl::{
    caller::EnvMarkers,
    identity::HostIdentity,
    inspect::StateInspection,
    state_root::{INVALID_ROOT_MESSAGE, InvalidStateRoot, StateRoot},
};
use hf_interfaces::ctl::dispatch::{CtlServices, Outcome, dispatch};
use serde_json::Value;
use std::cell::Cell;

const MARKER: &str = "Only a verified human may repair the resource ledger: HARFLOW_TASK_ID, PB_TASK_ID or a worker depth is set; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const UNDECIDABLE: &str = "Only a verified human may repair the resource ledger: it could not be established that no agent is running this";

struct Services {
    markers: EnvMarkers,
    invalid_root: bool,
    root_reads: Cell<usize>,
}

impl Services {
    fn new(markers: EnvMarkers, invalid_root: bool) -> Self {
        Self {
            markers,
            invalid_root,
            root_reads: Cell::new(0),
        }
    }
}

impl CtlServices for Services {
    fn caller_markers(&self) -> EnvMarkers {
        self.markers
    }

    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        self.root_reads.set(self.root_reads.get() + 1);
        if self.invalid_root {
            Err(InvalidStateRoot {
                message: INVALID_ROOT_MESSAGE,
            })
        } else {
            Ok(StateRoot::from_normalized("/unused-fixture-root".into()))
        }
    }

    fn host_identity(&self) -> HostIdentity {
        panic!("refusal must not inspect host identity")
    }

    fn inspect(&self, _: &StateRoot) -> StateInspection {
        panic!("refusal must not inspect state")
    }
}

fn invoke(services: &Services, args: &[&str]) -> Outcome {
    dispatch(
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        services,
    )
}

fn assert_refusal(outcome: &Outcome, json: bool, code: &str, message: &str) {
    assert_eq!(outcome.code, 1, "{outcome:?}");
    assert_eq!(outcome.stderr, format!("harflow-ctl: error: {message}\n"));
    if json {
        let document: Value = serde_json::from_str(&outcome.stdout).unwrap();
        assert_eq!(document["v"], 1);
        assert_eq!(document["format"], "harflow.ctl");
        assert_eq!(document["error"]["code"], code);
        assert_eq!(document["error"]["message"], message);
    } else {
        assert!(outcome.stdout.is_empty(), "{outcome:?}");
    }
}

#[test]
fn markers_refuse_before_root_resolution_even_without_platform_reads() {
    for non_empty in [false, true] {
        for invalid_root in [false, true] {
            for json in [false, true] {
                let services = Services::new(
                    EnvMarkers {
                        present: true,
                        non_empty,
                    },
                    invalid_root,
                );
                let args = if json {
                    vec!["resources-repair", "--json"]
                } else {
                    vec!["resources-repair"]
                };
                assert_refusal(&invoke(&services, &args), json, "agent_caller", MARKER);
                assert_eq!(services.root_reads.get(), 0);
            }
        }
    }
}

#[test]
fn unavailable_read_ports_and_rejected_roots_are_undecidable() {
    for invalid_root in [false, true] {
        for json in [false, true] {
            let services = Services::new(EnvMarkers::default(), invalid_root);
            let args = if json {
                vec!["resources-repair", "--json"]
            } else {
                vec!["resources-repair"]
            };
            assert_refusal(
                &invoke(&services, &args),
                json,
                "caller_undecidable",
                UNDECIDABLE,
            );
            assert_eq!(services.root_reads.get(), 1);
        }
    }
}

#[test]
fn help_and_bad_syntax_precede_marker_and_root_checks() {
    let services = Services::new(
        EnvMarkers {
            present: true,
            non_empty: false,
        },
        true,
    );
    let help = invoke(&services, &["resources-repair", "--help"]);
    assert_eq!(help.code, 0, "{help:?}");
    assert!(
        help.stdout
            .contains("usage: harflow-ctl resources-repair [-h] [--json]")
    );
    assert!(help.stdout.contains("unavailable"));
    assert!(help.stderr.is_empty());
    let invalid = invoke(&services, &["resources-repair", "--unknown", "--json"]);
    assert_eq!(invalid.code, 2, "{invalid:?}");
    let document: Value = serde_json::from_str(&invalid.stdout).unwrap();
    assert_eq!(document["error"]["code"], "usage");
    assert!(!invalid.stderr.contains("verified human"));
    assert_eq!(services.root_reads.get(), 0);
}

#[test]
fn release_markers_and_missing_read_ports_ignore_the_session_flag_and_target_shape() {
    let marker = MARKER.replace(
        "repair the resource ledger",
        "release a resource reservation",
    );
    let undecidable = UNDECIDABLE.replace(
        "repair the resource ledger",
        "release a resource reservation",
    );
    for target in [
        "--reservation-id",
        "--reservation-id=",
        "--reservation-id=malformed",
    ] {
        for session in [false, true] {
            for json in [false, true] {
                let mut args = vec!["resources-release", target];
                if target == "--reservation-id" {
                    args.push("malformed");
                }
                args.push("--confirm-uncertain");
                if session {
                    args.push("--also-release-session");
                }
                if json {
                    args.push("--json");
                }
                let marked = Services::new(
                    EnvMarkers {
                        present: true,
                        non_empty: false,
                    },
                    true,
                );
                assert_refusal(&invoke(&marked, &args), json, "agent_caller", &marker);
                assert_eq!(marked.root_reads.get(), 0);

                let unmarked = Services::new(EnvMarkers::default(), false);
                assert_refusal(
                    &invoke(&unmarked, &args),
                    json,
                    "caller_undecidable",
                    &undecidable,
                );
                assert_eq!(unmarked.root_reads.get(), 1);
            }
        }
    }
}

#[test]
fn release_help_and_required_options_precede_authority() {
    let services = Services::new(
        EnvMarkers {
            present: true,
            non_empty: false,
        },
        true,
    );
    let help = invoke(&services, &["resources-release", "--help"]);
    assert_eq!(help.code, 0, "{help:?}");
    for expected in [
        "usage: harflow-ctl resources-release",
        "--reservation-id",
        "--confirm-uncertain",
        "--also-release-session",
        "--json",
        "unavailable",
    ] {
        assert!(help.stdout.contains(expected), "{help:?}");
    }
    assert!(help.stderr.is_empty());
    let cases: &[(&[&str], &str)] = &[
        (
            &["resources-release", "--json"],
            "the following arguments are required: --reservation-id, --confirm-uncertain",
        ),
        (
            &["resources-release", "--reservation-id", "x", "--json"],
            "the following arguments are required: --confirm-uncertain",
        ),
        (
            &["resources-release", "--confirm-uncertain", "--json"],
            "the following arguments are required: --reservation-id",
        ),
        (
            &["resources-release", "--reservation-id", "--json"],
            "argument --reservation-id: expected one argument",
        ),
    ];
    for (args, message) in cases {
        let result = invoke(&services, args);
        assert_eq!(result.code, 2, "{result:?}");
        let document: Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(document["error"]["code"], "usage");
        assert_eq!(document["error"]["message"], *message, "{result:?}");
        assert_eq!(
            result.stderr,
            format!("harflow-ctl resources-release: error: {message}\n")
        );
    }
    for args in [
        &[
            "resources-release",
            "--reservation-id",
            "x",
            "--confirm-uncertain",
            "extra",
            "--json",
        ][..],
        &[
            "resources-release",
            "--reservation-id",
            "x",
            "--confirm-uncertain",
            "--unknown",
            "--json",
        ][..],
    ] {
        let result = invoke(&services, args);
        assert_eq!(result.code, 2, "{result:?}");
        let document: Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(document["error"]["code"], "usage");
        assert!(!result.stderr.contains("verified human"));
    }
    assert_eq!(services.root_reads.get(), 0);
}
