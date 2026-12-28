//! The launch configuration and enforcement disclosure carried in launch-intent metadata.
//! Absent for the legacy unrestricted launch, whose metadata bytes are unchanged.
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{
        ClaudePromptPolicy, Freedom, LaunchBackend, LaunchOptions, ReasoningEffort, StdinShape,
        TurnCap,
    },
};
use serde_json::{Map, Value, json};

pub(super) const POLICY_V2: &str = "public-task-v2";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchMetadata {
    pub options: LaunchOptions,
    pub shape: StdinShape,
    pub backend: LaunchBackend,
    pub enforcement: Enforcement,
}

pub(super) fn enforcement_value(e: &Enforcement) -> Value {
    json!({"freedom":e.freedom.as_str(),"mechanism":e.mechanism,"os_enforced":e.os_enforced,
        "writes_confined":e.writes_confined,"writable_roots":e.writable_roots,
        "commit_push_blocked":e.commit_push_blocked,
        "direct_commit_commands_denied":e.direct_commit_commands_denied,
        "local_commit":e.local_commit.as_str(),"publish_attempts_allowed":e.publish_attempts_allowed,
        "network_access":e.network_access.as_str(),"caveats":e.caveats})
}

/// Overrides the legacy permission and policy and adds the v2 members.
pub(super) fn insert(object: &mut Map<String, Value>, launch: &LaunchMetadata) {
    let o = &launch.options;
    object.insert("permission".into(), o.freedom.as_str().into());
    object.insert("policy".into(), POLICY_V2.into());
    let mut transport = json!({"max_turns":o.max_turns.map(TurnCap::get),
        "reasoning_effort":o.reasoning_effort.map(ReasoningEffort::as_str),
        "network":o.network,"stdin":launch.shape.token()});
    if let Some(token) = launch.backend.extension() {
        transport["prompt_policy"] = token.into();
    }
    object.insert("launch".into(), transport);
    object.insert("enforcement".into(), enforcement_value(&launch.enforcement));
}

/// A canonical launch is never the legacy shape and its cap, shape and model agree.
pub(super) fn valid(launch: &LaunchMetadata, model: Option<&str>) -> bool {
    let o = &launch.options;
    !(o.is_legacy()
        && launch.shape.is_live()
        && launch.backend == LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac))
        && launch.backend.permits(
            launch.shape,
            o.max_turns,
            hf_domain::task_runtime::BackgroundRequirement::Required,
        )
        && o.model.as_deref() == model
        && launch.enforcement.freedom == o.freedom
}

fn strings(value: &Value) -> Result<Vec<String>, InvalidIntent> {
    value
        .as_array()
        .ok_or(InvalidIntent)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or(InvalidIntent))
        .collect()
}
fn flag(value: &Value, key: &str) -> Result<bool, InvalidIntent> {
    value.get(key).and_then(Value::as_bool).ok_or(InvalidIntent)
}
fn word<'a>(value: &'a Value, key: &str) -> Result<&'a str, InvalidIntent> {
    value.get(key).and_then(Value::as_str).ok_or(InvalidIntent)
}
fn decode_enforcement(value: &Value) -> Result<Enforcement, InvalidIntent> {
    Ok(Enforcement {
        freedom: Freedom::parse(word(value, "freedom")?).ok_or(InvalidIntent)?,
        mechanism: word(value, "mechanism")?.to_owned(),
        os_enforced: flag(value, "os_enforced")?,
        writes_confined: flag(value, "writes_confined")?,
        writable_roots: strings(value.get("writable_roots").ok_or(InvalidIntent)?)?,
        commit_push_blocked: flag(value, "commit_push_blocked")?,
        direct_commit_commands_denied: flag(value, "direct_commit_commands_denied")?,
        local_commit: LocalCommit::parse(word(value, "local_commit")?).ok_or(InvalidIntent)?,
        publish_attempts_allowed: flag(value, "publish_attempts_allowed")?,
        network_access: NetworkAccess::parse(word(value, "network_access")?)
            .ok_or(InvalidIntent)?,
        caveats: strings(value.get("caveats").ok_or(InvalidIntent)?)?,
    })
}

/// `None` for the legacy policy; the caller re-encodes and compares bytes for strictness.
pub(super) fn decode(
    root: &Value,
    model: Option<&str>,
) -> Result<Option<LaunchMetadata>, InvalidIntent> {
    match word(root, "policy")? {
        "first-public-task-v1" => return Ok(None),
        POLICY_V2 => {}
        _ => return Err(InvalidIntent),
    }
    let launch = root.get("launch").ok_or(InvalidIntent)?;
    let cap = match launch.get("max_turns").ok_or(InvalidIntent)? {
        Value::Null => None,
        n => Some(
            n.as_u64()
                .and_then(|n| TurnCap::new(i128::from(n)))
                .ok_or(InvalidIntent)?,
        ),
    };
    let effort = match launch.get("reasoning_effort").ok_or(InvalidIntent)? {
        Value::Null => None,
        v => Some(ReasoningEffort::parse(v.as_str().ok_or(InvalidIntent)?).ok_or(InvalidIntent)?),
    };
    let network = match launch.get("network").ok_or(InvalidIntent)? {
        Value::Null => None,
        v => Some(v.as_bool().ok_or(InvalidIntent)?),
    };
    let value = LaunchMetadata {
        options: LaunchOptions {
            freedom: Freedom::parse(word(root, "permission")?).ok_or(InvalidIntent)?,
            max_turns: cap,
            model: model.map(str::to_owned),
            reasoning_effort: effort,
            network,
        },
        shape: StdinShape::parse(word(launch, "stdin")?).ok_or(InvalidIntent)?,
        backend: decode_backend(root, launch)?,
        enforcement: decode_enforcement(root.get("enforcement").ok_or(InvalidIntent)?)?,
    };
    valid(&value, model)
        .then_some(Some(value))
        .ok_or(InvalidIntent)
}

fn decode_backend(root: &Value, launch: &Value) -> Result<LaunchBackend, InvalidIntent> {
    match word(root, "backend")? {
        "codex" if launch.get("prompt_policy").is_none() => Ok(LaunchBackend::Codex),
        "claude" => Ok(LaunchBackend::Claude(match launch.get("prompt_policy") {
            None => ClaudePromptPolicy::RecordedMac,
            Some(Value::String(token)) => {
                ClaudePromptPolicy::from_extension(token).ok_or(InvalidIntent)?
            }
            _ => return Err(InvalidIntent),
        })),
        _ => Err(InvalidIntent),
    }
}
