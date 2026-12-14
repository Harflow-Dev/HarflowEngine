//! Public wire identity constants and host naming.
pub const PRODUCT: &str = "harflow";
pub const PRODUCT_VERSION: &str = "0.0.13+rust";
pub const WIRE_VERSION: u32 = 1;
pub const CTL_FORMAT: &str = "harflow.ctl";
pub const SETUP_FORMAT: &str = "harflow.setup";
pub const EVENT_FORMAT: &str = "harflow.event";
pub const VERSION_INFO_FORMAT: &str = "harflow.version-info";
pub const PROGRAM: &str = "harflow-ctl";
/// What an advertised capability depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Always advertised.
    Always,
    /// Advertised wherever the setup host is compiled, independent of the other gates.
    Setup,
    /// Advertised only where the store-backed reads exist (macOS arm64), after the paths it
    /// qualifies pass.
    Store,
    /// Advertised wherever `state-recover` is served, independent of the store-backed reads.
    Recovery,
    /// Advertised only where the task-control paths exist (run, resume, cancel, artifacts;
    /// macOS arm64).
    Control,
}
/// One advertised capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    pub name: &'static str,
    pub gate: Gate,
}
const fn always(name: &'static str) -> Capability {
    Capability {
        name,
        gate: Gate::Always,
    }
}
const fn gated(name: &'static str) -> Capability {
    Capability {
        name,
        gate: Gate::Store,
    }
}
const fn recovery_gated(name: &'static str) -> Capability {
    Capability {
        name,
        gate: Gate::Recovery,
    }
}
const fn control_gated(name: &'static str) -> Capability {
    Capability {
        name,
        gate: Gate::Control,
    }
}
/// Advertised capabilities in the order of the canonical Python list (`wire_contracts.py`
/// `CAPABILITIES`). The list grows only when a path and its evidence land.
pub const CAPABILITIES: [Capability; 15] = [
    gated("task-pending-launch.v1"),
    gated("interaction-events.v1"),
    always("ctl.v1"),
    Capability {
        name: "setup.v1",
        gate: Gate::Setup,
    },
    always("version-info.v1"),
    recovery_gated("state-recovery.v1"),
    gated("statistics-page.v1"),
    gated("task-event-page.v1"),
    gated("task-prompt.v1"),
    gated("task-successors.v1"),
    gated("task-list-watch.v1"),
    control_gated("task-artifacts.v1"),
    gated("task-continuation-stop.v1"),
    control_gated("task-cancel-intent.v1"),
    control_gated("run-background-requirement.v1"),
];
/// The names a handshake lists, in canonical order: the store-gated ones only when the
/// store-backed reads exist, `state-recovery.v1` only when recovery is served, and the
/// task-control ones only when the control paths exist. Setup eligibility is supplied by the host.
pub fn capabilities_with(
    store_reads: bool,
    recovery: bool,
    control: bool,
    setup: bool,
) -> Vec<&'static str> {
    CAPABILITIES
        .iter()
        .filter(|capability| match capability.gate {
            Gate::Always => true,
            Gate::Setup => setup,
            Gate::Store => store_reads,
            Gate::Recovery => recovery,
            Gate::Control => control,
        })
        .map(|capability| capability.name)
        .collect()
}
/// Legacy capability projection without setup, where task control follows the store-backed reads.
pub fn capabilities_for(store_reads: bool, recovery: bool) -> Vec<&'static str> {
    capabilities_with(store_reads, recovery, store_reads, false)
}
/// Legacy capability projection without setup, where recovery and control follow the
/// store-backed reads.
pub fn capabilities(store_reads: bool) -> Vec<&'static str> {
    capabilities_for(store_reads, store_reads)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostIdentity {
    pub os: String,
    pub architecture: String,
}
impl HostIdentity {
    /// Maps Rust target names to the names the public contract uses.
    pub fn from_rust(os: &str, architecture: &str) -> Self {
        let name = match os {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        };
        let machine = match (os, architecture) {
            ("macos", "aarch64") => "arm64",
            ("windows", "x86_64") => "AMD64",
            ("windows", "aarch64") => "ARM64",
            (_, other) => other,
        };
        Self {
            os: name.to_string(),
            architecture: machine.to_string(),
        }
    }
}
