//! The closed launch configuration bound into a declared invitation. The legacy shape keeps the
//! first checkpoint's bytes; every other shape is length-prefixed and strictly decoded.
use super::invitation::{Reader, text};
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    launch_options::{
        ClaudePromptPolicy, Freedom, LaunchOptions, ReasoningEffort, StdinShape, TurnCap,
    },
    task_runtime::BackgroundRequirement,
};

const V2_PREFIX: &[u8] = b"public-task-v2/claude/background-declaration-v1/";
const LEGACY_REQUIRED: &[u8] =
    b"first-public-task-v1/claude/unrestricted/background-declaration-v1/required";
const LEGACY_INCIDENTAL: &[u8] =
    b"first-public-task-v1/claude/unrestricted/background-declaration-v1/incidental/600000";

/// The caller's declaration: the background requirement, the launch options and the stdin shape.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredLaunch {
    pub requirement: BackgroundRequirement,
    pub launch: LaunchOptions,
    pub shape: StdinShape,
    pub prompt_policy: ClaudePromptPolicy,
}
impl DeclaredLaunch {
    pub fn legacy(requirement: BackgroundRequirement) -> Self {
        Self {
            requirement,
            launch: LaunchOptions::legacy(),
            shape: StdinShape::Live,
            prompt_policy: ClaudePromptPolicy::RecordedMac,
        }
    }
    /// The unrestricted, option-free, live shape of the first checkpoint.
    pub fn is_legacy(&self) -> bool {
        self.launch.is_legacy()
            && self.shape.is_live()
            && self.prompt_policy == ClaudePromptPolicy::RecordedMac
    }
    /// The nested invitation's policy text (D4): the policy names the authority it grants.
    pub fn policy(&self) -> String {
        if self.is_legacy() {
            return super::invitation::POLICY.into();
        }
        let requirement = match self.requirement {
            BackgroundRequirement::Required => "required",
            BackgroundRequirement::Incidental => "incidental",
        };
        [
            "public-task-v2/",
            self.launch.freedom.as_str(),
            "/",
            requirement,
            self.prompt_policy
                .extension()
                .map_or("".into(), |s| format!("/{s}"))
                .as_str(),
        ]
        .concat()
    }
}

fn requirement_token(requirement: BackgroundRequirement) -> &'static str {
    match requirement {
        BackgroundRequirement::Required => "required",
        BackgroundRequirement::Incidental => "incidental/600000",
    }
}

/// The exact configuration bytes of a declaration.
pub fn declared_configuration(declared: &DeclaredLaunch) -> Result<Vec<u8>, InvalidIntent> {
    if declared.is_legacy() {
        return Ok(match declared.requirement {
            BackgroundRequirement::Required => LEGACY_REQUIRED,
            BackgroundRequirement::Incidental => LEGACY_INCIDENTAL,
        }
        .to_vec());
    }
    // Capped shapes are the only ones that carry a cap, and live carries none.
    let options = &declared.launch;
    if declared.shape.is_live() == options.max_turns.is_some()
        || !declared.prompt_policy.permits(declared.shape)
    {
        return Err(InvalidIntent);
    }
    let mut out = V2_PREFIX.to_vec();
    text(&mut out, options.freedom.as_str())?;
    text(&mut out, declared.shape.token())?;
    text(
        &mut out,
        &options
            .max_turns
            .map(TurnCap::as_decimal)
            .unwrap_or_default(),
    )?;
    out.push(u8::from(options.model.is_some()));
    text(&mut out, options.model.as_deref().unwrap_or(""))?;
    text(
        &mut out,
        options.reasoning_effort.map_or("", ReasoningEffort::as_str),
    )?;
    text(
        &mut out,
        match options.network {
            None => "",
            Some(true) => "true",
            Some(false) => "false",
        },
    )?;
    text(&mut out, requirement_token(declared.requirement))?;
    if let Some(token) = declared.prompt_policy.extension() {
        text(&mut out, token)?;
    }
    Ok(out)
}

fn decode_requirement(token: &str) -> Result<BackgroundRequirement, InvalidIntent> {
    [
        BackgroundRequirement::Required,
        BackgroundRequirement::Incidental,
    ]
    .into_iter()
    .find(|r| requirement_token(*r) == token)
    .ok_or(InvalidIntent)
}

/// Strict decode of configuration bytes: the legacy strings or a canonical v2 record.
pub fn decode_declared_configuration(bytes: &[u8]) -> Result<DeclaredLaunch, InvalidIntent> {
    for requirement in [
        BackgroundRequirement::Required,
        BackgroundRequirement::Incidental,
    ] {
        let legacy = DeclaredLaunch::legacy(requirement);
        if declared_configuration(&legacy)? == bytes {
            return Ok(legacy);
        }
    }
    let body = bytes.strip_prefix(V2_PREFIX).ok_or(InvalidIntent)?;
    let mut r = Reader { bytes: body, at: 0 };
    let freedom = Freedom::parse(&r.text()?).ok_or(InvalidIntent)?;
    let shape = StdinShape::parse(&r.text()?).ok_or(InvalidIntent)?;
    let max_turns = match r.text()?.as_str() {
        "" => None,
        digits => Some(
            digits
                .parse::<i128>()
                .ok()
                .and_then(TurnCap::new)
                .ok_or(InvalidIntent)?,
        ),
    };
    let present = match r.take(1)? {
        [0] => false,
        [1] => true,
        _ => return Err(InvalidIntent),
    };
    let model = r.text()?;
    let reasoning_effort = match r.text()?.as_str() {
        "" => None,
        level => Some(ReasoningEffort::parse(level).ok_or(InvalidIntent)?),
    };
    let network = match r.text()?.as_str() {
        "" => None,
        "true" => Some(true),
        "false" => Some(false),
        _ => return Err(InvalidIntent),
    };
    let requirement = decode_requirement(&r.text()?)?;
    let prompt_policy = if r.at == body.len() {
        ClaudePromptPolicy::RecordedMac
    } else {
        ClaudePromptPolicy::from_extension(&r.text()?).ok_or(InvalidIntent)?
    };
    let declared = DeclaredLaunch {
        requirement,
        launch: LaunchOptions {
            freedom,
            max_turns,
            model: present.then_some(model),
            reasoning_effort,
            network,
        },
        shape,
        prompt_policy,
    };
    if r.at != body.len() || declared_configuration(&declared)? != bytes {
        return Err(InvalidIntent);
    }
    Ok(declared)
}
