//! Narrow first execution-observation admission values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    pub backend: String,
    /// `None` and the empty string mean the default freedom.
    pub freedom: Option<String>,
    pub repo: String,
    pub prompt: String,
    pub background_requirement: hf_domain::task_runtime::BackgroundRequirement,
    pub max_turns: Option<hf_domain::py_int::PyInt>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub network: Option<bool>,
}
impl RunRequest {
    pub fn raw_options(&self) -> hf_domain::launch_options::RawLaunchOptions {
        hf_domain::launch_options::RawLaunchOptions {
            freedom: self.freedom.clone(),
            max_turns: self.max_turns.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            network: self.network,
        }
    }
}
/// Why a run did not start. `State` and `Busy` are definite refusals made before T0: no
/// inventory write, launch reservation, launch intent, record, launch process or spawn exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunFailure {
    Refused(String),
    Unknown(String),
    /// The root is not one this engine may use. Built only from the run path's
    /// lease-free classification, so its reason is exactly what `state-inspect` reports.
    State(hf_domain::ctl::inspect::StateInspection),
    /// `state_busy`: the root stayed unavailable until the launch reserve began.
    Busy(String),
}
