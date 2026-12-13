#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `state-recover` and `state-recovery.v1` follow the recovery gate alone; the store-backed
//! reads follow theirs. All four combinations of the two gates.
use hf_domain::ctl::{
    identity::{HostIdentity, capabilities, capabilities_for},
    inspect::{InspectReason, InspectStatus, StateInspection},
    state_root::{InvalidStateRoot, StateRoot},
};
use hf_interfaces::ctl::{
    cli::{Parsed, parse_ctl, parse_ctl_with},
    dispatch::{CtlServices, dispatch},
};
use serde_json::Value;

struct Services {
    reads: bool,
    recovery: bool,
}

impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized("/tmp/harflow-state".into()))
    }
    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust("linux", "x86_64")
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
        self.reads
    }
    fn recovery_supported(&self) -> bool {
        self.recovery
    }
}

const GATES: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

#[test]
fn capabilities_advertise_state_recovery_by_the_recovery_gate_alone() {
    for (reads, recovery) in GATES {
        let listed = capabilities_for(reads, recovery);
        assert_eq!(
            listed.contains(&"state-recovery.v1"),
            recovery,
            "{reads} {recovery}"
        );
        assert_eq!(
            listed.contains(&"statistics-page.v1"),
            reads,
            "{reads} {recovery}"
        );
        assert!(listed.contains(&"ctl.v1") && listed.contains(&"version-info.v1"));
    }
    assert_eq!(
        capabilities_for(false, true),
        ["ctl.v1", "version-info.v1", "state-recovery.v1"]
    );
    assert_eq!(capabilities_for(true, true), capabilities(true));
    assert_eq!(capabilities_for(false, false), capabilities(false));
}

#[test]
fn version_info_lists_capabilities_per_gate() {
    for (reads, recovery) in GATES {
        let outcome = dispatch(
            &args(&["version-info", "--json"]),
            &Services { reads, recovery },
        );
        assert_eq!(outcome.code, 0);
        let document: Value = serde_json::from_str(&outcome.stdout).unwrap();
        let listed: Vec<&str> = document["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(
            listed,
            capabilities_for(reads, recovery),
            "{reads} {recovery}"
        );
    }
}

#[test]
fn state_recover_is_a_command_exactly_when_recovery_is_served() {
    for (reads, recovery) in GATES {
        let parsed = parse_ctl_with(
            &args(&[
                "state-recover",
                "--operation-id",
                "op",
                "--confirmation-token",
                "token",
            ]),
            reads,
            recovery,
        );
        assert_eq!(
            matches!(parsed, Ok(Parsed::StateRecover { .. })),
            recovery,
            "{reads} {recovery}"
        );
        let list = parse_ctl_with(&args(&["list"]), reads, recovery);
        assert_eq!(list.is_ok(), reads, "{reads} {recovery}");
    }
}

#[test]
fn invalid_choice_lists_state_recover_after_mcp_allowlist_only_when_recovery_is_served() {
    for (reads, recovery) in GATES {
        let error = parse_ctl_with(&args(&["bogus"]), reads, recovery).unwrap_err();
        let choices = error.message.split("(choose from ").nth(1).unwrap();
        let after_allowlist = "'mcp-allowlist', 'state-recover'";
        assert_eq!(
            choices.contains(after_allowlist),
            recovery,
            "{reads} {recovery}"
        );
        assert_eq!(
            choices.contains("'state-recover'"),
            recovery,
            "{reads} {recovery}"
        );
        assert_eq!(choices.contains("'list'"), reads, "{reads} {recovery}");
    }
}

#[test]
fn parse_ctl_ties_both_gates_to_the_store_reads_as_before() {
    for reads in [false, true] {
        assert_eq!(
            parse_ctl(&args(&["state-recover", "--help"]), reads),
            parse_ctl_with(&args(&["state-recover", "--help"]), reads, reads)
        );
    }
}

#[test]
fn default_recovery_gate_follows_the_store_reads() {
    struct Plain(bool);
    impl CtlServices for Plain {
        fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
            Ok(StateRoot::from_normalized("/tmp/harflow-state".into()))
        }
        fn host_identity(&self) -> HostIdentity {
            HostIdentity::from_rust("linux", "x86_64")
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
            self.0
        }
    }
    assert!(Plain(true).recovery_supported());
    assert!(!Plain(false).recovery_supported());
}
