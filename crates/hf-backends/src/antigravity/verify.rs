//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
use hf_application::backend_launch::{LaunchRequest, PlanRefusal};
use hf_domain::{launch_options::LaunchPlan, text::py_is_blank};

pub(super) fn check_values(
    cwd: &str,
    model: Option<&str>,
    resume: Option<&str>,
) -> Result<(), PlanRefusal> {
    if cwd.starts_with('-') || py_is_blank(cwd) {
        return Err(PlanRefusal::Unsafe("invalid antigravity --add-dir value"));
    }
    if model.is_some_and(|model| model.starts_with('-')) {
        return Err(PlanRefusal::Unsafe("invalid antigravity --model value"));
    }
    if resume.is_some_and(|id| id.starts_with('-') || py_is_blank(id)) {
        return Err(PlanRefusal::Unsafe(
            "invalid antigravity --conversation value",
        ));
    }
    Ok(())
}

pub(super) fn verify(
    launch: &super::AntigravityLaunch<'_>,
    request: &LaunchRequest<'_>,
    resume: Option<&str>,
    plan: &LaunchPlan,
) -> Result<(), PlanRefusal> {
    let expected = launch.build(request, resume)?;
    if plan.args != expected.args {
        return Err(PlanRefusal::Unsafe(
            "antigravity arguments differ from the request",
        ));
    }
    if plan.stdin != expected.stdin {
        return Err(PlanRefusal::Unsafe(
            "antigravity stdin differs from the request",
        ));
    }
    if plan.env != expected.env {
        return Err(PlanRefusal::Unsafe(
            "antigravity environment differs from the request",
        ));
    }
    if plan.prompt_arg != expected.prompt_arg {
        return Err(PlanRefusal::Unsafe(
            "antigravity prompt index differs from the request",
        ));
    }
    Ok(())
}
