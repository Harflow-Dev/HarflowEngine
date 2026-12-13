//! The launch-dependent members of the task projection: freedom, enforcement, caps and input.
use super::{metadata_launch::LaunchMetadata, projection::legacy_enforcement};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    backend_capabilities::{Enforcement, NetworkAccess},
    launch_options::{Freedom, StdinShape},
};
use serde_json::{Map, Value, json};

const READ_ONLY_NOTE: &str = "Read-only describes agent tool permissions; the harness may still persist session history, logs and configuration in its own user state directory.";
/// tasks.py `_UNCONTROLLED_NETWORK_NOTICE`, appended when `network=True` met no network barrier.
pub const UNCONTROLLED_NETWORK_NOTICE: &str = "network=True was accepted, but harflow_mcp cannot establish an effective network barrier on this backend. Its requested settings do not establish whether this run can reach the network; inherited authority and the surrounding environment can affect access. This is not a claim of reachability either way.";

/// Python's `Enforcement.as_dict()` for a launch without extra paths, approvals or git preparation.
pub fn enforcement_projection(e: &Enforcement) -> Value {
    let mut caveats = e.caveats.clone();
    if e.freedom == Freedom::ReadOnly {
        caveats.push(READ_ONLY_NOTE.into());
    }
    json!({"extra_writable_paths":[],"extra_path_certification":null,"freedom":e.freedom.as_str(),
        "mechanism":e.mechanism,"os_enforced":e.os_enforced,"writes_confined":e.writes_confined,
        "writable_roots":e.writable_roots,"commit_push_blocked":e.commit_push_blocked,
        "direct_commit_commands_denied":e.direct_commit_commands_denied,
        "local_commit":e.local_commit.as_str(),"publish_attempts_allowed":e.publish_attempts_allowed,
        "publish_attempts_allowed_by_polybridge":e.publish_attempts_allowed,
        "network_access":e.network_access.as_str(),"caveats":caveats})
}

pub struct LaunchProjection {
    freedom: &'static str,
    max_turns: Option<u64>,
    reasoning_effort: Option<&'static str>,
    shape: StdinShape,
    network_notice: bool,
    enforcement: Value,
}
impl LaunchProjection {
    /// `None` is the legacy unrestricted launch, whose projection is a fixed document.
    pub fn from_launch(launch: Option<&LaunchMetadata>) -> Self {
        let Some(launch) = launch else {
            return Self {
                freedom: "unrestricted",
                max_turns: None,
                reasoning_effort: None,
                shape: StdinShape::Live,
                network_notice: false,
                enforcement: legacy_enforcement(),
            };
        };
        let o = &launch.options;
        Self {
            freedom: o.freedom.as_str(),
            max_turns: o.max_turns.map(|c| c.get()),
            reasoning_effort: o.reasoning_effort.map(|e| e.as_str()),
            shape: launch.shape,
            network_notice: o.network == Some(true)
                && launch.enforcement.network_access == NetworkAccess::NotControlled,
            enforcement: enforcement_projection(&launch.enforcement),
        }
    }
    /// The projection of the metadata a task was launched with; absent bytes are the legacy launch.
    pub fn from_metadata(bytes: Option<&[u8]>) -> Result<Self, InvalidIntent> {
        let Some(bytes) = bytes else {
            return Ok(Self::from_launch(None));
        };
        let m = super::decode_metadata(bytes)?;
        Ok(Self::from_launch(m.launch.as_ref()))
    }
    /// Python reports no live channel for a run that never takes input (supervision.py:80,122).
    pub(super) fn apply(&self, object: &mut Map<String, Value>, terminal: bool) {
        let live = self.shape.is_live();
        let channel = match (live, terminal) {
            (false, _) => "not_applicable",
            (true, true) => "closed",
            (true, false) => "unknown",
        };
        object.insert("input_channel".into(), channel.into());
        object.insert("supervision".into(),json!({"capture_state":if terminal {"observed_terminal"}else{"unknown"},"last_captured_output_at":null,"last_captured_output_source":null,"live_input_state":channel,"owner_state":"undecidable","process_state":"undecidable"}));
        object.insert("freedom".into(), self.freedom.into());
        object.insert("enforcement".into(), self.enforcement.clone());
        object.insert("max_turns".into(), json!(self.max_turns));
        object.insert("reasoning_effort".into(), json!(self.reasoning_effort));
        object.insert("live_input".into(), live.into());
        if self.network_notice {
            let notices = object
                .entry("notices")
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(list) = notices.as_array_mut() {
                list.push(UNCONTROLLED_NETWORK_NOTICE.into());
            }
        }
    }
}
