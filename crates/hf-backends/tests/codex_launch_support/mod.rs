//! Shared builders for the Codex launch planner tests.
#![allow(dead_code)]
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal};
use hf_backends::codex::CodexLaunch;
use hf_domain::{
    launch_options::{Freedom, LaunchOptions, LaunchPlan, ReasoningEffort},
    task_launch::CliSessionId,
};

pub const CWD: &str = "/tmp/repo";
pub const PROMPT: &str = "do a thing";
pub const SESSION: &str = "6d1f3a52-0c9e-4b7a-a1c4-9f2e8d5b7c10";
/// Python's argv budget for a positional prompt, in UTF-8 bytes.
pub const BIG: usize = 32 * 1024;

pub fn session() -> CliSessionId {
    CliSessionId::new(SESSION.into()).unwrap()
}
pub fn options(freedom: Freedom, network: Option<bool>) -> LaunchOptions {
    LaunchOptions {
        freedom,
        max_turns: None,
        model: None,
        reasoning_effort: None,
        network,
    }
}
pub fn full(freedom: Freedom, network: Option<bool>) -> LaunchOptions {
    LaunchOptions {
        model: Some("gpt-x".into()),
        reasoning_effort: Some(ReasoningEffort::Xhigh),
        ..options(freedom, network)
    }
}
pub fn request<'a>(options: &'a LaunchOptions, cwd: &'a str, prompt: &'a str) -> LaunchRequest<'a> {
    LaunchRequest {
        session: None,
        prompt,
        cwd,
        options,
    }
}
pub fn plan(options: &LaunchOptions, prompt: &str) -> Result<LaunchPlan, PlanRefusal> {
    CodexLaunch::default().plan(&request(options, CWD, prompt))
}
pub fn planned(options: &LaunchOptions, prompt: &str) -> LaunchPlan {
    plan(options, prompt).unwrap()
}
pub fn args(plan: &LaunchPlan) -> Vec<&str> {
    plan.args.iter().map(String::as_str).collect()
}
pub fn verify(options: &LaunchOptions, prompt: &str, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
    CodexLaunch::default().verify(&request(options, CWD, prompt), plan)
}
/// The verdict of a plan mutated by `change`, against the request it was planned from.
pub fn verdict(
    options: &LaunchOptions,
    prompt: &str,
    change: impl FnOnce(&mut LaunchPlan),
) -> Result<(), PlanRefusal> {
    let mut plan = planned(options, prompt);
    change(&mut plan);
    verify(options, prompt, &plan)
}
pub fn refused(
    options: &LaunchOptions,
    prompt: &str,
    reason: &'static str,
    change: impl FnOnce(&mut LaunchPlan),
) {
    assert_eq!(
        verdict(options, prompt, change),
        Err(PlanRefusal::Unsafe(reason))
    );
}
pub fn index_of(args: &[String], token: &str) -> usize {
    args.iter().position(|a| a == token).unwrap()
}
/// Inserts `extra` just before the first `--`: one more option group in the region.
pub fn add(plan: &mut LaunchPlan, extra: &[&str]) {
    let at = index_of(&plan.args, "--");
    plan.args
        .splice(at..at, extra.iter().map(|s| (*s).to_owned()));
    fix_prompt_arg(plan);
}
/// Removes the `count` tokens starting at the first occurrence of `token`.
pub fn remove(plan: &mut LaunchPlan, token: &str, count: usize) {
    let at = index_of(&plan.args, token);
    plan.args.drain(at..at + count);
    fix_prompt_arg(plan);
}
/// Removes an option's value together with the `-c` that introduces it.
pub fn remove_pair(plan: &mut LaunchPlan, value: &str) {
    let at = index_of(&plan.args, value);
    plan.args.drain(at - 1..=at);
    fix_prompt_arg(plan);
}
pub fn replace(plan: &mut LaunchPlan, from: &str, to: &str) {
    let at = index_of(&plan.args, from);
    plan.args[at] = to.to_owned();
}
/// A mutated positional plan still names its final argument as the prompt.
pub fn fix_prompt_arg(plan: &mut LaunchPlan) {
    if plan.prompt_arg.is_some() {
        plan.prompt_arg = plan.args.len().checked_sub(1);
    }
}
