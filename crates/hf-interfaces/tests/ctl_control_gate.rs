#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The store-backed reads, `state-recover` and the task-control paths follow their own
//! gates. All eight combinations of (reads, recovery, control).
use hf_domain::ctl::{
    identity::{HostIdentity, capabilities, capabilities_for, capabilities_with},
    inspect::{InspectReason, InspectStatus, StateInspection},
    state_root::{InvalidStateRoot, StateRoot},
};
use hf_interfaces::ctl::{
    cli::{CtlFlags, Parsed, parse_ctl, parse_ctl_flags, parse_ctl_with},
    dispatch::{CtlServices, dispatch},
};
use serde_json::Value;

struct Services(CtlFlags);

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
        self.0.reads
    }
    fn recovery_supported(&self) -> bool {
        self.0.recovery
    }
    fn control_supported(&self) -> bool {
        self.0.control
    }
}

fn combinations() -> Vec<CtlFlags> {
    let mut all = Vec::new();
    for reads in [false, true] {
        for recovery in [false, true] {
            for control in [false, true] {
                all.push(CtlFlags {
                    reads,
                    recovery,
                    control,
                    inventory: false,
                });
            }
        }
    }
    all
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn choices(flags: CtlFlags) -> Vec<String> {
    let error = parse_ctl_flags(&args(&["bogus"]), flags).unwrap_err();
    let text = error.message.split("(choose from ").nth(1).unwrap();
    text.trim_end_matches(')')
        .split(", ")
        .map(|name| name.trim_matches('\'').to_string())
        .collect()
}

#[test]
fn capabilities_follow_each_gate() {
    const CONTROL: [&str; 3] = [
        "task-artifacts.v1",
        "task-cancel-intent.v1",
        "run-background-requirement.v1",
    ];
    for flags in combinations() {
        let listed = capabilities_with(flags.reads, flags.recovery, flags.control, false);
        assert_eq!(listed.contains(&"state-recovery.v1"), flags.recovery);
        assert_eq!(listed.contains(&"statistics-page.v1"), flags.reads);
        assert_eq!(listed.contains(&"task-continuation-stop.v1"), flags.reads);
        for name in CONTROL {
            assert_eq!(listed.contains(&name), flags.control, "{flags:?} {name}");
        }
        assert!(listed.contains(&"ctl.v1") && listed.contains(&"version-info.v1"));
    }
}

#[test]
fn the_linux_shape_lists_eleven_names_in_canonical_order() {
    assert_eq!(
        capabilities_with(true, true, false, false),
        [
            "task-pending-launch.v1",
            "interaction-events.v1",
            "ctl.v1",
            "version-info.v1",
            "state-recovery.v1",
            "statistics-page.v1",
            "task-event-page.v1",
            "task-prompt.v1",
            "task-successors.v1",
            "task-list-watch.v1",
            "task-continuation-stop.v1",
        ]
    );
}

#[test]
fn the_older_entry_points_tie_control_to_the_reads() {
    for reads in [false, true] {
        assert_eq!(
            capabilities(reads),
            capabilities_with(reads, reads, reads, false)
        );
        for recovery in [false, true] {
            assert_eq!(
                capabilities_for(reads, recovery),
                capabilities_with(reads, recovery, reads, false)
            );
            assert_eq!(
                parse_ctl_with(&args(&["bogus"]), reads, recovery),
                parse_ctl_flags(
                    &args(&["bogus"]),
                    CtlFlags {
                        reads,
                        recovery,
                        control: reads,
                        inventory: false,
                    }
                )
            );
        }
        assert_eq!(
            parse_ctl(&args(&["bogus"]), reads),
            parse_ctl_flags(&args(&["bogus"]), CtlFlags::tied(reads))
        );
    }
}

#[test]
fn the_all_true_choice_list_keeps_its_order() {
    assert_eq!(
        choices(CtlFlags::tied(true)),
        [
            "version-info",
            "state-inspect",
            "mcp-allowlist",
            "state-recover",
            "register-artifact",
            "list",
            "status",
            "status-batch",
            "task-list-page",
            "task-events",
            "task-prompt",
            "task-artifacts",
            "recovery-activity",
            "interaction-events",
            "statistics-page",
            "task-list-watch",
            "task-pending-page",
            "task-pending-status",
            "workflow-validate",
            "workflow-list",
            "workflow-get",
            "workflow-save",
            "workflow-delete",
        ]
    );
}

#[test]
fn inventory_choice_is_inserted_after_mcp_allowlist() {
    let mut expected = choices(CtlFlags::tied(true));
    let index = expected
        .iter()
        .position(|name| name == "mcp-allowlist")
        .unwrap()
        + 1;
    expected.insert(index, "backends".to_owned());
    assert_eq!(
        choices(CtlFlags {
            inventory: true,
            ..CtlFlags::tied(true)
        }),
        expected
    );
}

#[test]
fn choices_follow_each_gate() {
    const CONTROL: [&str; 2] = ["register-artifact", "task-artifacts"];
    const READS: [&str; 12] = [
        "list",
        "status",
        "status-batch",
        "task-list-page",
        "task-events",
        "task-prompt",
        "recovery-activity",
        "interaction-events",
        "statistics-page",
        "task-list-watch",
        "task-pending-page",
        "task-pending-status",
    ];
    for flags in combinations() {
        let listed = choices(flags);
        let has = |name: &str| listed.iter().any(|item| item == name);
        assert_eq!(has("state-recover"), flags.recovery, "{flags:?}");
        for name in CONTROL {
            assert_eq!(has(name), flags.control, "{flags:?} {name}");
        }
        for name in READS.into_iter().chain(["workflow-list", "workflow-get"]) {
            assert_eq!(has(name), flags.reads, "{flags:?} {name}");
        }
        assert!(has("version-info") && has("workflow-save"));
    }
}

#[test]
fn run_and_resume_follow_control_while_the_reads_parse() {
    let run = args(&[
        "run",
        "--backend",
        "claude",
        "--freedom",
        "unrestricted",
        "--repo",
        "/repo",
        "--prompt",
        "x",
    ]);
    for flags in combinations() {
        let ran = parse_ctl_flags(&run, flags);
        assert_eq!(matches!(ran, Ok(Parsed::Run { .. })), flags.control);
        let resumed = parse_ctl_flags(&args(&["resume", "task-1"]), flags);
        assert_eq!(matches!(resumed, Ok(Parsed::Resume { .. })), flags.control);
        assert_eq!(
            parse_ctl_flags(&args(&["list"]), flags).is_ok(),
            flags.reads,
            "{flags:?}"
        );
        let artifacts = parse_ctl_flags(&args(&["task-artifacts", "task-1"]), flags);
        assert_eq!(artifacts.is_ok(), flags.control, "{flags:?}");
        let status = parse_ctl_flags(&args(&["status", "task-1"]), flags);
        assert_eq!(status.is_ok(), flags.reads, "{flags:?}");
    }
}

#[test]
fn version_info_lists_capabilities_per_gate() {
    for flags in combinations() {
        let outcome = dispatch(&args(&["version-info", "--json"]), &Services(flags));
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
            capabilities_with(flags.reads, flags.recovery, flags.control, false),
            "{flags:?}"
        );
    }
}

#[test]
fn default_control_gate_follows_the_store_reads() {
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
    assert!(Plain(true).control_supported());
    assert!(!Plain(false).control_supported());
}
