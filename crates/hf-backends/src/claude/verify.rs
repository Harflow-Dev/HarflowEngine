//! Port of claude.py `assert_safe` (3ce4b9d:851-1069), restricted to the shapes P05a writes.
//! The prompt and stdin bytes are re-derived from the request, so a plan can differ from it in
//! no byte: stdin content, positional tail and every option are compared exactly.
use super::argv::{
    CAPPED_POSITIONAL_MAX, DISALLOWED_TOOLS, LIVE_INPUT_FORMAT, allowed, denies, permission_mode,
};
use hf_application::{
    backend_launch::{LaunchRequest, PlanRefusal},
    task_launch::LiveInputCodecPort,
};
use hf_domain::launch_options::{ClaudePromptPolicy, LaunchOptions, LaunchPlan, StdinPlan};

type Check = Result<(), PlanRefusal>;
fn unsafe_(reason: &'static str) -> PlanRefusal {
    PlanRefusal::Unsafe(reason)
}
/// claude.py:137: refused rather than merely unused.
const FORBIDDEN_FLAGS: [&str; 4] = [
    "--strict-mcp-config",
    "--setting-sources",
    "--safe-mode",
    "--bare",
];
/// claude.py:147-166. Every value flag takes a following value; none is spelled `--flag=value`.
const BOOLEAN_FLAGS: [&str; 3] = [
    "--verbose",
    "--include-partial-messages",
    "--forward-subagent-text",
];
const VALUE_FLAGS: [&str; 16] = [
    "--permission-prompt-tool",
    "--permission-prompts",
    "--add-dir",
    "--output-format",
    "--input-format",
    "--permission-mode",
    "--disallowedTools",
    "--allowedTools",
    "--max-turns",
    "--model",
    "--effort",
    "--session-id",
    "--resume",
    "--agents",
    "--settings",
    "--append-system-prompt",
];

struct Seen<'a>(Vec<(&'a str, &'a str)>);
impl<'a> Seen<'a> {
    /// The strict walk (claude.py `_parse_options`): any token this backend would not have
    /// written, or a value claude would parse as an option, is refused.
    fn walk(options: &'a [String]) -> Result<Self, PlanRefusal> {
        let mut seen = Vec::new();
        let mut index = 0;
        while let Some(token) = options.get(index).map(String::as_str) {
            if BOOLEAN_FLAGS.contains(&token) {
                seen.push((token, ""));
                index += 1;
            } else if VALUE_FLAGS.contains(&token) {
                let value = options
                    .get(index + 1)
                    .ok_or(unsafe_("option without a value"))?;
                if value.starts_with('-') {
                    return Err(unsafe_("option value that claude would parse as an option"));
                }
                seen.push((token, value.as_str()));
                index += 2;
            } else {
                return Err(unsafe_("unrecognised option token"));
            }
        }
        Ok(Self(seen))
    }
    fn all(&self, flag: &str) -> Vec<&'a str> {
        self.0
            .iter()
            .filter(|(f, _)| *f == flag)
            .map(|(_, v)| *v)
            .collect()
    }
    /// `expected` is the one value the flag must carry, or `None` when it must be absent.
    fn exactly(&self, flag: &str, expected: Option<&str>, why: &'static str) -> Check {
        match (expected, self.all(flag).as_slice()) {
            (None, []) => Ok(()),
            (Some(want), [got]) if *got == want => Ok(()),
            _ => Err(unsafe_(why)),
        }
    }
}

/// Splits the plan into its option region and checks the stdin wiring of its shape.
fn region<'a>(
    codec: &dyn LiveInputCodecPort,
    request: &LaunchRequest<'_>,
    plan: &'a LaunchPlan,
) -> Result<&'a [String], PlanRefusal> {
    let args = &plan.args;
    if args.first().map(String::as_str) != Some("-p") {
        return Err(unsafe_("unrecognised claude argv layout"));
    }
    let separator = args.iter().position(|a| a == "--");
    match (&plan.stdin, separator) {
        (StdinPlan::PipeOnce(bytes), None) => {
            if bytes.is_empty() || bytes != request.prompt.as_bytes() {
                return Err(unsafe_("capped text stdin differs from the prompt"));
            }
            Ok(&args[1..])
        }
        (StdinPlan::Live(bytes), None) => {
            let line = codec
                .encode_user_line(request.prompt)
                .map_err(|_| PlanRefusal::Codec)?;
            if *bytes != line || bytes.iter().filter(|b| **b == b'\n').count() != 1 {
                return Err(unsafe_(
                    "live input is not the canonical single prompt line",
                ));
            }
            Ok(&args[1..])
        }
        (StdinPlan::Null, Some(at)) => {
            // Positional arity: claude declares exactly one positional, the prompt.
            let [prompt] = &args[at + 1..] else {
                return Err(unsafe_("expected exactly one positional argument"));
            };
            if prompt.len() > CAPPED_POSITIONAL_MAX || prompt != request.prompt {
                return Err(unsafe_(
                    "positional prompt differs from the request or is too large",
                ));
            }
            Ok(&args[1..at])
        }
        _ => Err(unsafe_("stdin shape does not match the argument layout")),
    }
}

pub(super) fn verify(
    codec: &dyn LiveInputCodecPort,
    policy: ClaudePromptPolicy,
    request: &LaunchRequest<'_>,
    plan: &LaunchPlan,
) -> Check {
    if !policy.permits(plan.shape()) {
        return Err(unsafe_("prompt transport violates selected policy"));
    }
    if !plan.env.is_empty() {
        return Err(unsafe_("claude takes no environment contribution"));
    }
    let session = request
        .session
        .ok_or(unsafe_("claude needs a chosen session id"))?;
    let options = region(codec, request, plan)?;
    if options
        .iter()
        .any(|t| t == "--dangerously-skip-permissions")
    {
        return Err(unsafe_(
            "--dangerously-skip-permissions discards the permission layer",
        ));
    }
    if options
        .iter()
        .any(|t| FORBIDDEN_FLAGS.contains(&t.as_str()))
    {
        return Err(unsafe_(
            "flag would cut the agent off from inherited settings",
        ));
    }
    let seen = Seen::walk(options)?;
    let launch = request.options;
    let live = matches!(plan.stdin, StdinPlan::Live(_));
    // Options this adapter never writes in P05a, including the second session spelling.
    for flag in [
        "--add-dir",
        "--append-system-prompt",
        "--resume",
        "--permission-prompt-tool",
        "--permission-prompts",
        "--agents",
        "--settings",
        "--forward-subagent-text",
    ] {
        seen.exactly(flag, None, "an option this backend does not write")?;
    }
    for flag in ["--verbose", "--include-partial-messages"] {
        seen.exactly(flag, Some(""), "boolean flag must appear exactly once")?;
    }
    let input_format = match &plan.stdin {
        StdinPlan::Live(_) => Some(LIVE_INPUT_FORMAT),
        StdinPlan::PipeOnce(_) => Some("text"),
        StdinPlan::Null => None,
    };
    seen.exactly(
        "--input-format",
        input_format,
        "wrong --input-format for the shape",
    )?;
    // Never together: --max-turns with live input is unmeasured. Capped shapes carry the cap.
    let cap = launch.max_turns.map(|c| c.as_decimal());
    if live == cap.is_some() {
        return Err(unsafe_("--max-turns does not match the stdin shape"));
    }
    options_match(&seen, launch, cap.as_deref(), session.as_str())?;
    // The prompt token is explicit and final: only the positional shape carries one.
    let carries = matches!(plan.stdin, StdinPlan::Null);
    if plan.prompt_arg != carries.then(|| plan.args.len().wrapping_sub(1)) {
        return Err(unsafe_("prompt argument does not match the stdin shape"));
    }
    Ok(())
}

/// The options whose values the request fixes exactly.
fn options_match(
    seen: &Seen<'_>,
    launch: &LaunchOptions,
    cap: Option<&str>,
    session: &str,
) -> Check {
    seen.exactly("--max-turns", cap, "--max-turns differs from the request")?;
    seen.exactly(
        "--output-format",
        Some("stream-json"),
        "--output-format must be stream-json",
    )?;
    seen.exactly(
        "--permission-mode",
        Some(permission_mode(launch.freedom)),
        "--permission-mode does not match the freedom",
    )?;
    seen.exactly(
        "--disallowedTools",
        denies(launch.freedom).then_some(DISALLOWED_TOOLS),
        "--disallowedTools does not match the freedom",
    )?;
    seen.exactly(
        "--allowedTools",
        allowed(launch.freedom),
        "--allowedTools does not match the freedom",
    )?;
    seen.exactly(
        "--model",
        launch.model.as_deref().filter(|m| !m.is_empty()),
        "--model differs from the request",
    )?;
    seen.exactly(
        "--effort",
        launch.reasoning_effort.map(|e| e.as_str()),
        "--effort differs from the request",
    )?;
    if session.trim().is_empty() {
        return Err(unsafe_("session flag with no session id"));
    }
    seen.exactly(
        "--session-id",
        Some(session),
        "exactly one matching --session-id",
    )
}
