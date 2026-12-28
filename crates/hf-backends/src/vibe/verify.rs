use hf_application::backend_launch::{LaunchRequest, PlanRefusal};
use hf_domain::{launch_options::LaunchPlan, text::py_is_blank};

pub(super) fn check_values(cwd: &str, resume: Option<&str>) -> Result<(), PlanRefusal> {
    if cwd.starts_with('-') || py_is_blank(cwd) {
        return Err(PlanRefusal::Unsafe("invalid vibe --workdir value"));
    }
    if resume.is_some_and(|id| id.starts_with('-') || py_is_blank(id)) {
        return Err(PlanRefusal::Unsafe("invalid vibe --resume value"));
    }
    Ok(())
}

pub(super) fn verify(
    request: &LaunchRequest<'_>,
    resume: Option<&str>,
    plan: &LaunchPlan,
) -> Result<(), PlanRefusal> {
    let expected = super::build(request, resume)?;
    if plan.args != expected.args {
        return Err(PlanRefusal::Unsafe(
            "vibe arguments differ from the request",
        ));
    }
    if plan.stdin != expected.stdin {
        return Err(PlanRefusal::Unsafe("vibe stdin differs from the request"));
    }
    if plan.env != expected.env {
        return Err(PlanRefusal::Unsafe(
            "vibe environment differs from the request",
        ));
    }
    if plan.prompt_arg != expected.prompt_arg {
        return Err(PlanRefusal::Unsafe(
            "vibe prompt index differs from the request",
        ));
    }
    Ok(())
}
