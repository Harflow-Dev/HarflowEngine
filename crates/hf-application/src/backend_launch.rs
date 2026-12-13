//! The launch-side seam each backend adapter implements, and the neutral capability check.
//! Evidence: HarflowMCP 3ce4b9d ctl.py:1658-1666, server.py:315-411, backends/base.py:1012-1092.
use hf_domain::{
    backend_capabilities::{BackendCapabilities, Enforcement},
    launch_options::{
        CapabilityRefusal, Freedom, LaunchOptions, LaunchPlan, RawLaunchOptions, ReasoningEffort,
        TurnCap,
    },
    py_int::PyInt,
    task_launch::CliSessionId,
};

pub struct LaunchRequest<'a> {
    /// `None` is reserved for backends that do not choose their session id.
    pub session: Option<&'a CliSessionId>,
    pub prompt: &'a str,
    pub cwd: &'a str,
    pub options: &'a LaunchOptions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanRefusal {
    Capability,
    InvalidPrompt,
    Codec,
    Unsafe(&'static str),
}

pub trait BackendLaunchPlanner {
    fn capabilities(&self) -> &'static BackendCapabilities;
    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal>;
    /// Port of the backend's `assert_safe`: validates a whole plan against the request.
    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal>;
    /// Narrow on purpose: enforcement may depend on the repository but never on prompt or session.
    fn enforcement(
        &self,
        cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal>;
}

/// Order of ctl.py:1658-1666: freedom, turn cap, effort, model, network.
pub fn check_launch_options(
    caps: &BackendCapabilities,
    raw: &RawLaunchOptions,
) -> Result<LaunchOptions, CapabilityRefusal> {
    let freedom = match raw.freedom.as_deref() {
        None | Some("") => Freedom::DEFAULT,
        Some(text) => Freedom::parse(text)
            .ok_or_else(|| CapabilityRefusal::UnknownFreedom(text.to_owned()))?,
    };
    let max_turns = turn_cap(caps, raw.max_turns.as_ref())?;
    let reasoning_effort = effort(caps, raw.reasoning_effort.as_deref())?;
    if let Some(model) = &raw.model
        && !caps.supports_model_selection
    {
        return Err(CapabilityRefusal::ModelUnsupported {
            backend: caps.name,
            model: model.clone(),
        });
    }
    network(caps, freedom, raw.network)?;
    // Rust-only bound (P-P05-7): last, so every Python refusal keeps its precedence.
    Ok(LaunchOptions {
        freedom,
        max_turns: max_turns.transpose()?,
        model: raw.model.clone(),
        reasoning_effort,
        network: raw.network,
    })
}

fn decimal(value: &PyInt) -> String {
    format!("{}{}", if value.negative { "-" } else { "" }, value.digits)
}
/// The outer error is a Python refusal; the inner one the Rust-only upper bound.
type Cap = Option<Result<TurnCap, CapabilityRefusal>>;
fn turn_cap(caps: &BackendCapabilities, value: Option<&PyInt>) -> Result<Cap, CapabilityRefusal> {
    let Some(value) = value else { return Ok(None) };
    if value.negative || value.digits == "0" {
        return Err(CapabilityRefusal::TurnCapBelowOne(decimal(value)));
    }
    if !caps.supports_turn_cap {
        return Err(CapabilityRefusal::TurnCapUnsupported {
            backend: caps.name,
            max_turns: decimal(value),
        });
    }
    Ok(Some(
        value
            .digits
            .parse::<u64>()
            .ok()
            .and_then(|n| TurnCap::new(i128::from(n)))
            .ok_or_else(|| CapabilityRefusal::TurnCapTooLarge(decimal(value))),
    ))
}
fn effort(
    caps: &BackendCapabilities,
    value: Option<&str>,
) -> Result<Option<ReasoningEffort>, CapabilityRefusal> {
    let Some(text) = value else { return Ok(None) };
    let level = ReasoningEffort::parse(text)
        .ok_or_else(|| CapabilityRefusal::UnknownEffort(text.to_owned()))?;
    let capability = &caps.reasoning_effort;
    if !capability.accepts_parameter {
        return Err(CapabilityRefusal::EffortUnsupported {
            backend: caps.name,
            effort: text.to_owned(),
        });
    }
    if !capability.levels.contains(&level) {
        return Err(CapabilityRefusal::EffortLevel {
            backend: caps.name,
            effort: text.to_owned(),
            levels: capability.levels,
        });
    }
    Ok(Some(level))
}
/// base.py check_network: `None` always passes.
pub fn network(
    caps: &BackendCapabilities,
    freedom: Freedom,
    value: Option<bool>,
) -> Result<(), CapabilityRefusal> {
    let control = &caps.network_control;
    match value {
        Some(true) if !control.can_enable.contains(&freedom) => {
            Err(CapabilityRefusal::NetworkEnable {
                backend: caps.name,
                freedom,
                allowed: control.can_enable,
            })
        }
        Some(false) if control.can_block.is_empty() => {
            Err(CapabilityRefusal::NetworkNoBarrier { backend: caps.name })
        }
        Some(false) if !control.can_block.contains(&freedom) => {
            Err(CapabilityRefusal::NetworkBlock {
                backend: caps.name,
                freedom,
                allowed: control.can_block,
            })
        }
        _ => Ok(()),
    }
}
