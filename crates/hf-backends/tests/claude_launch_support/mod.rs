//! Shared builders for the Claude launch planner tests.
#![allow(dead_code)]
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal},
    task_launch::LiveInputCodecPort,
};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::{
    launch_options::{ClaudePromptPolicy, Freedom, LaunchOptions, LaunchPlan, TurnCap},
    task_launch::{CliSessionId, LaunchRefusal},
};

pub const SESSION: &str = "6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10";

/// One line, `\n` escaped by Debug formatting: a stand-in for the canonical encoder.
pub struct LineCodec;
impl LiveInputCodecPort for LineCodec {
    fn encode_user_line(&self, prompt: &str) -> Result<Vec<u8>, LaunchRefusal> {
        Ok(format!("{{\"user\":{prompt:?}}}\n").into_bytes())
    }
}

pub fn session() -> CliSessionId {
    CliSessionId::new(SESSION.into()).unwrap()
}
pub fn options(freedom: Freedom, cap: Option<u64>) -> LaunchOptions {
    LaunchOptions {
        freedom,
        max_turns: cap.map(|c| TurnCap::new(i128::from(c)).unwrap()),
        model: None,
        reasoning_effort: None,
        network: None,
    }
}
pub fn plan_for(options: &LaunchOptions, prompt: &str) -> LaunchPlan {
    plan_for_policy(options, prompt, ClaudePromptPolicy::RecordedMac)
}
pub fn plan_for_policy(
    options: &LaunchOptions,
    prompt: &str,
    policy: ClaudePromptPolicy,
) -> LaunchPlan {
    let session = session();
    let request = LaunchRequest {
        session: Some(&session),
        prompt,
        cwd: "/tmp",
        options,
    };
    ClaudeLaunch::with_policy(&LineCodec, policy)
        .plan(&request)
        .unwrap()
}
pub fn index_of(args: &[String], flag: &str) -> usize {
    args.iter().position(|a| a == flag).unwrap()
}
pub fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

impl LineCodec {
    pub fn line(&self, prompt: &str) -> Vec<u8> {
        self.encode_user_line(prompt).unwrap()
    }
}

pub const PROMPT: &str = "Fix the parser.";
pub const BIG: usize = 32 * 1024 + 1;

pub fn verdict(
    options: &LaunchOptions,
    prompt: &str,
    edit: impl FnOnce(&mut LaunchPlan),
) -> Result<(), PlanRefusal> {
    let mut plan = plan_for(options, prompt);
    edit(&mut plan);
    let session = session();
    let request = LaunchRequest {
        session: Some(&session),
        prompt,
        cwd: "/tmp",
        options,
    };
    ClaudeLaunch::new(&LineCodec).verify(&request, &plan)
}
pub fn refused(
    options: &LaunchOptions,
    prompt: &str,
    reason: &'static str,
    edit: impl FnOnce(&mut LaunchPlan),
) {
    assert_eq!(
        verdict(options, prompt, edit),
        Err(PlanRefusal::Unsafe(reason))
    );
}
pub fn add(plan: &mut LaunchPlan, tokens: &[&str]) {
    // Inserted before the stdin-shape tail so a positional plan keeps its separator last.
    let at = plan.args.iter().position(|a| a == "--session-id").unwrap();
    for (i, t) in tokens.iter().enumerate() {
        plan.args.insert(at + i, (*t).to_owned());
    }
}
pub fn replace(plan: &mut LaunchPlan, from: &str, to: &str) {
    let at = index_of(&plan.args, from);
    plan.args[at] = to.into();
}
pub fn live(freedom: Freedom) -> LaunchOptions {
    options(freedom, None)
}
pub fn positional(freedom: Freedom) -> LaunchOptions {
    options(freedom, Some(2))
}
