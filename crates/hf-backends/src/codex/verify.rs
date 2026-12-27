//! Port of codex.py `assert_safe` (3ce4b9d:752-951) for starts and resumes. The request is
//! available, so the cwd, model, effort, thread, prompt and stdin bytes are compared exactly: a plan can
//! differ from its request in no byte. Reasons are static: the argv is never echoed.
use super::Shape;
use super::argv::{
    NETWORK_DISABLE_PAIR, NETWORK_ENABLE_PAIR, effort_pair, network_pair, sandbox_mode, uses_stdin,
};
use super::capabilities::CODEX_CAPABILITIES;
use super::walk::{Seen, unsafe_};
use hf_application::backend_launch::{LaunchRequest, PlanRefusal, network};
use hf_domain::{
    launch_options::{LaunchPlan, StdinPlan},
    text::py_is_blank,
};

type Check = Result<(), PlanRefusal>;

/// codex.py:644-646, 672-674: a resume needs a thread id, and a codex run mints its own session id
/// and has no turn cap. All are refused by `plan` and `verify` themselves, not only by the neutral check.
pub(super) fn reject_unsupported(request: &LaunchRequest<'_>, shape: Shape<'_>) -> Check {
    if matches!(shape, Shape::Resume("")) {
        return Err(unsafe_(
            "resuming codex needs the thread id its first run reported",
        ));
    }
    if request.session.is_some() {
        return Err(unsafe_("codex mints its own session id"));
    }
    if request.options.max_turns.is_some() {
        return Err(PlanRefusal::Capability);
    }
    Ok(())
}

pub(super) fn verify(request: &LaunchRequest<'_>, shape: Shape<'_>, plan: &LaunchPlan) -> Check {
    if !plan.env.is_empty() {
        return Err(unsafe_("codex takes no environment contribution"));
    }
    reject_unsupported(request, shape)?;
    let options = request.options;
    network(&CODEX_CAPABILITIES, options.freedom, options.network)
        .map_err(|_| PlanRefusal::Capability)?;
    let args = &plan.args;
    if args.first().map(String::as_str) != Some("exec") {
        return Err(unsafe_("unrecognised codex argv layout"));
    }
    let Some(separator) = args.iter().position(|a| a == "--") else {
        return Err(unsafe_("no `--` separator before the prompt"));
    };
    let seen = verify_shape(
        request,
        shape,
        plan,
        &args[1..separator],
        &args[separator + 1..],
    )?;
    exactly_one_each(&seen, request)?;
    let (enables, disables) = (
        seen.count("-c", NETWORK_ENABLE_PAIR),
        seen.count("-c", NETWORK_DISABLE_PAIR),
    );
    if enables > 0 && disables > 0 {
        return Err(unsafe_("both network overrides are present"));
    }
    let wanted = network_pair(options);
    if enables != usize::from(wanted == Some(NETWORK_ENABLE_PAIR))
        || disables != usize::from(wanted == Some(NETWORK_DISABLE_PAIR))
    {
        return Err(unsafe_("network override does not match the request"));
    }
    seen.exactly(
        "-m",
        options.model.as_deref().filter(|m| !m.is_empty()),
        "-m differs from the request",
    )?;
    if seen.efforts()
        != options
            .reasoning_effort
            .map(effort_pair)
            .into_iter()
            .collect::<Vec<_>>()
    {
        return Err(unsafe_(
            "reasoning effort override differs from the request",
        ));
    }
    Ok(())
}

/// The options whose values or multiplicity the request fixes.
fn exactly_one_each(seen: &Seen<'_>, request: &LaunchRequest<'_>) -> Check {
    seen.exactly("--json", Some(""), "expected exactly one --json")?;
    seen.exactly(
        "--skip-git-repo-check",
        Some(""),
        "expected exactly one --skip-git-repo-check",
    )?;
    if py_is_blank(request.cwd) {
        return Err(unsafe_("-C names no directory"));
    }
    seen.exactly("-C", Some(request.cwd), "-C differs from the request")?;
    seen.exactly(
        "-s",
        Some(sandbox_mode(request.options.freedom)),
        "sandbox mode does not match the freedom",
    )?;
    if let Some(model) = &request.options.model
        && !model.is_empty()
        && py_is_blank(model)
    {
        return Err(unsafe_("-m names no model"));
    }
    if seen.count("-c", super::argv::APPROVAL_PAIR) != 1 {
        return Err(unsafe_(
            "expected exactly one approval_policy never override",
        ));
    }
    Ok(())
}

/// Checks the positionals, stdin and option region against the shape the caller asked for.
fn verify_shape<'a>(
    request: &LaunchRequest<'_>,
    shape: Shape<'_>,
    plan: &LaunchPlan,
    region: &'a [String],
    positionals: &[String],
) -> Result<Seen<'a>, PlanRefusal> {
    stdin_wiring(request, plan, prompt_positional(shape, positionals)?)?;
    if region
        .iter()
        .any(|t| t == "--dangerously-bypass-approvals-and-sandbox")
    {
        return Err(unsafe_(
            "--dangerously-bypass-approvals-and-sandbox discards the sandbox",
        ));
    }
    let (seen, resume) = Seen::walk(region)?;
    match (shape, resume) {
        (Shape::Start, true) => Err(unsafe_("resume is not a fresh launch")),
        (Shape::Resume(_), false) => Err(unsafe_("expected a resume launch")),
        _ => Ok(seen),
    }
}

/// The prompt after the first `--`. A resume without its prompt would make codex read the prompt as
/// a session id and continue another conversation, so the thread id is compared, not only counted.
fn prompt_positional<'a>(
    shape: Shape<'_>,
    positionals: &'a [String],
) -> Result<&'a str, PlanRefusal> {
    match (shape, positionals) {
        (Shape::Start, [prompt]) => Ok(prompt),
        (Shape::Start, _) => Err(unsafe_(
            "expected exactly one positional argument after `--`",
        )),
        (Shape::Resume(thread), [actual, prompt]) if thread == actual => Ok(prompt),
        (Shape::Resume(_), [_, _]) => Err(unsafe_("thread id differs from the request")),
        (Shape::Resume(_), _) => Err(unsafe_(
            "expected exactly two positional arguments after `--`",
        )),
    }
}

/// The stdin wiring of the prompt, given its positional.
fn stdin_wiring(request: &LaunchRequest<'_>, plan: &LaunchPlan, only: &str) -> Check {
    let last = plan.args.len() - 1;
    match &plan.stdin {
        StdinPlan::PipeOnce(bytes) => {
            let carries = uses_stdin(request.prompt) && only == "-" && plan.prompt_arg.is_none();
            // codex.py:784 refuses input whose `bytes.strip()` is empty; `plan` refuses a blank prompt.
            let blank = bytes.iter().all(u8::is_ascii_whitespace) || py_is_blank(request.prompt);
            if !carries || blank || bytes != request.prompt.as_bytes() {
                return Err(unsafe_(
                    "one-shot stdin differs from the prompt or its `-` tail",
                ));
            }
        }
        StdinPlan::Null => {
            if uses_stdin(request.prompt) || only != request.prompt || plan.prompt_arg != Some(last)
            {
                return Err(unsafe_("positional prompt differs from the request"));
            }
        }
        StdinPlan::Live(_) => return Err(unsafe_("codex has no live input")),
    }
    Ok(())
}
