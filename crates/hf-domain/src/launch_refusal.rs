//! The refusals a capability check produces, with the texts Python gives them.
//! Evidence: HarflowMCP 3ce4b9d server.py:315-411, backends/base.py:1012-1092.
use crate::launch_options::{Freedom, ReasoningEffort};
use crate::text::py_repr;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CapabilityRefusal {
    EmptyPrompt,
    UnknownFreedom(String),
    TurnCapBelowOne(String),
    TurnCapTooLarge(String),
    TurnCapUnsupported {
        backend: &'static str,
        max_turns: String,
    },
    UnknownEffort(String),
    EffortUnsupported {
        backend: &'static str,
        effort: String,
    },
    EffortLevel {
        backend: &'static str,
        effort: String,
        levels: &'static [ReasoningEffort],
    },
    ModelUnsupported {
        backend: &'static str,
        model: String,
    },
    ModelInvalid,
    NetworkEnable {
        backend: &'static str,
        freedom: Freedom,
        allowed: &'static [Freedom],
    },
    NetworkNoBarrier {
        backend: &'static str,
    },
    NetworkBlock {
        backend: &'static str,
        freedom: Freedom,
        allowed: &'static [Freedom],
    },
}

fn list(items: impl Iterator<Item = &'static str>) -> String {
    let quoted: Vec<String> = items.map(|i| ["'", i, "'"].concat()).collect();
    ["[", quoted.join(", ").as_str(), "]"].concat()
}
fn freedoms(items: &[Freedom]) -> String {
    list(items.iter().map(|f| f.as_str()))
}
fn efforts(items: &[ReasoningEffort]) -> String {
    list(items.iter().map(|e| e.as_str()))
}

impl CapabilityRefusal {
    /// The text Python gives the same refusal (server.py:315-411, base.py:1012-1092).
    pub fn message(&self) -> String {
        match self {
            Self::EmptyPrompt
            | Self::UnknownFreedom(_)
            | Self::TurnCapBelowOne(_)
            | Self::TurnCapTooLarge(_)
            | Self::TurnCapUnsupported { .. } => self.request_message(),
            Self::UnknownEffort(_) | Self::EffortUnsupported { .. } | Self::EffortLevel { .. } => {
                self.effort_message()
            }
            _ => self.model_network_message(),
        }
    }
    fn request_message(&self) -> String {
        match self {
            Self::EmptyPrompt => "prompt must be a non-empty string".into(),
            Self::UnknownFreedom(v) => [
                "unknown freedom ",
                &py_repr(v),
                "; expected one of ",
                &freedoms(&Freedom::ALL),
            ]
            .concat(),
            Self::TurnCapBelowOne(n) => ["max_turns must be >= 1, got ", n].concat(),
            Self::TurnCapTooLarge(n) => [
                "max_turns must be at most ",
                &i64::MAX.to_string(),
                ", got ",
                n,
            ]
            .concat(),
            Self::TurnCapUnsupported { backend, max_turns } => [
                "the ",
                backend,
                " CLI has no turn cap, so max_turns=",
                max_turns,
                " cannot be honoured; omit it, or use a backend whose capabilities report supports_turn_cap",
            ]
            .concat(),
            _ => String::new(),
        }
    }
    fn effort_message(&self) -> String {
        match self {
            Self::UnknownEffort(v) => [
                "unknown reasoning_effort ",
                &py_repr(v),
                "; expected one of ",
                &efforts(&ReasoningEffort::ALL),
            ]
            .concat(),
            Self::EffortUnsupported { backend, effort } => [
                "the ",
                backend,
                " CLI has no reasoning effort control, so reasoning_effort=",
                &py_repr(effort),
                " cannot be honoured; omit it, or use a backend whose capabilities report reasoning_effort.accepts_parameter",
            ]
            .concat(),
            Self::EffortLevel {
                backend,
                effort,
                levels,
            } => [
                "the ",
                backend,
                " CLI does not accept reasoning_effort=",
                &py_repr(effort),
                "; it accepts ",
                &efforts(levels),
            ]
            .concat(),
            _ => String::new(),
        }
    }
    fn model_network_message(&self) -> String {
        match self {
            Self::ModelUnsupported { backend, model } => [
                "the ",
                backend,
                " CLI has no model selection flag, so model=",
                &py_repr(model),
                " cannot be honoured; omit it, or use a backend whose capabilities report supports_model_selection",
            ]
            .concat(),
            Self::ModelInvalid => {
                "model must be at most 2048 bytes, contain no control character and not start with '-'"
                    .into()
            }
            Self::NetworkEnable {
                backend,
                freedom,
                allowed,
            } => [
                "the ",
                backend,
                " backend cannot enable network at freedom ",
                &py_repr(freedom.as_str()),
                "; network=True is accepted only at ",
                &freedoms(allowed),
                " — see its network_control caveats for why",
            ]
            .concat(),
            Self::NetworkNoBarrier { backend } => [
                "the ",
                backend,
                " backend has no network barrier of its own to raise, so network=False cannot be honoured; omit it, or use a backend whose capabilities report network_control.can_block",
            ]
            .concat(),
            Self::NetworkBlock {
                backend,
                freedom,
                allowed,
            } => [
                "the ",
                backend,
                " backend cannot block network at freedom ",
                &py_repr(freedom.as_str()),
                "; network=False is accepted only at ",
                &freedoms(allowed),
            ]
            .concat(),
            _ => String::new(),
        }
    }
}
