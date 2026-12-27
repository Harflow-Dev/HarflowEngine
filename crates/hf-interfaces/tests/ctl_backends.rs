#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Parsing and advisory output for the offline backend inventory.
use hf_domain::ctl::{
    identity::HostIdentity,
    inspect::StateInspection,
    state_root::{InvalidStateRoot, StateRoot},
};
use hf_interfaces::ctl::{
    cli::{CtlFlags, Parsed, parse_ctl_flags},
    dispatch::{BackendPresence, CtlServices, dispatch},
};
use serde_json::Value;

struct Services {
    supported: bool,
    installed: bool,
}

impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized(
            "/tmp/harflow-inventory-test".into(),
        ))
    }

    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust("linux", "x86_64")
    }

    fn inspect(&self, _root: &StateRoot) -> StateInspection {
        panic!("inventory must not inspect the state root")
    }

    fn backend_inventory_supported(&self) -> bool {
        self.supported
    }

    fn backend_inventory(&self) -> Option<BackendPresence> {
        assert!(self.supported);
        Some(BackendPresence {
            name: "claude",
            installed: self.installed,
        })
    }

    fn reads(&self) -> Option<hf_application::ctl::task_reads::Reads<'_>> {
        panic!("backends must not access store-read ports")
    }

    fn task_watch(
        &self,
        _root: &StateRoot,
    ) -> Option<Box<dyn hf_application::ctl::task_reads::WatchOpenPort + '_>> {
        panic!("backends must not access task-watch port")
    }
}

#[test]
fn unknown_argument_precedes_plain_output_refusal_in_both_json_orders() {
    let services = Services {
        supported: true,
        installed: true,
    };
    for argv in [
        args(&["backends", "--unknown", "--json"]),
        args(&["--unknown", "backends", "--json"]),
    ] {
        let output = dispatch(&argv, &services);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("unrecognized arguments: --unknown"));
        assert!(!output.stderr.contains("plain"));
        let document: Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(document["error"]["code"], "usage");
    }
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn inventory_parsing_follows_its_own_gate() {
    for reads in [false, true] {
        for inventory in [false, true] {
            let flags = CtlFlags {
                inventory,
                ..CtlFlags::tied(reads)
            };
            let parsed = parse_ctl_flags(&args(&["backends"]), flags);
            assert_eq!(matches!(parsed, Ok(Parsed::Backends)), inventory);
            let help = parse_ctl_flags(&args(&["backends", "-h"]), flags);
            assert_eq!(
                matches!(help, Ok(Parsed::Help(Some("backends")))),
                inventory
            );
        }
    }
}

#[test]
fn plain_output_reports_presence_and_json_refuses() {
    for (installed, expected) in [
        (true, "claude  installed\n"),
        (false, "claude  not found on PATH\n"),
    ] {
        let services = Services {
            supported: true,
            installed,
        };
        let plain = dispatch(&args(&["backends"]), &services);
        assert_eq!(plain.code, 0);
        assert_eq!(plain.stdout, expected);
        assert!(plain.stderr.is_empty());

        let json = dispatch(&args(&["backends", "--json"]), &services);
        assert_eq!(json.code, 2);
        let document: Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(document["error"]["code"], "usage");
        assert!(json.stderr.contains("plain"));
    }
}

#[test]
fn unknown_argument_reports_usage_without_inventory_row() {
    let services = Services {
        supported: true,
        installed: true,
    };
    let output = dispatch(&args(&["backends", "--unknown"]), &services);
    assert_eq!(output.code, 2);
    assert!(output.stderr.contains("unrecognized arguments: --unknown"));
    assert!(!output.stdout.contains("claude"));
}

#[test]
fn unsupported_inventory_is_an_invalid_choice_and_does_not_advertise_a_token() {
    let services = Services {
        supported: false,
        installed: false,
    };
    let supported = Services {
        supported: true,
        installed: false,
    };
    let invalid = dispatch(&args(&["backends"]), &services);
    assert_eq!(invalid.code, 2);
    assert!(invalid.stderr.contains("invalid choice: 'backends'"));
    let version = dispatch(&args(&["version-info", "--json"]), &services);
    let supported_version = dispatch(&args(&["version-info", "--json"]), &supported);
    let document: Value = serde_json::from_str(&version.stdout).unwrap();
    let supported_document: Value = serde_json::from_str(&supported_version.stdout).unwrap();
    assert_eq!(document["capabilities"], supported_document["capabilities"]);
    let capabilities = document["capabilities"].as_array().unwrap();
    assert!(!capabilities.iter().any(|value| {
        value
            .as_str()
            .is_some_and(|s| s.contains("backend-qualification") || s.contains("backend-models"))
    }));
}

#[test]
fn root_help_lists_inventory_only_when_supported() {
    for supported in [false, true] {
        let services = Services {
            supported,
            installed: false,
        };
        let help = dispatch(&args(&["-h"]), &services);
        assert_eq!(help.code, 0);
        assert!(help.stderr.is_empty());
        let listed = help
            .stdout
            .lines()
            .any(|line| line.trim_start().starts_with("backends "));
        assert_eq!(listed, supported);
    }
}
