//! Claude argv construction. Evidence: HarflowMCP 3ce4b9d backends/claude.py:114-177, 770-843.
use hf_domain::launch_options::{Freedom, LaunchOptions};

/// `Bash(git commit:*)` and `Bash(git push:*)`: one comma-separated value on purpose, the option is
/// variadic (claude.py:114-116).
pub(super) const DISALLOWED_TOOLS: &str = "Bash(git commit:*),Bash(git push:*)";
/// The publish allow-list (claude.py:125-132): deliberate command families, no raw `gh api`.
pub(super) const PUBLISH_ALLOWED: &str = "Bash(git commit:*),Bash(git push:*),Bash(gh pr create:*),Bash(gh pr edit:*),Bash(gh pr view:*),Bash(gh pr comment:*),Bash(gh pr review:*),Bash(gh pr checks:*),Bash(gh pr diff:*),Bash(gh pr list:*),Bash(gh repo view:*)";
pub(super) const LIVE_INPUT_FORMAT: &str = "stream-json";
/// claude.py:770: above this a capped prompt moves from argv to one-shot stdin.
pub(super) const CAPPED_POSITIONAL_MAX: usize = 32 * 1024;

pub(super) fn permission_mode(freedom: Freedom) -> &'static str {
    match freedom {
        Freedom::ReadOnly => "plan",
        Freedom::WriteInRepo | Freedom::Publish => "acceptEdits",
        Freedom::Unrestricted => "bypassPermissions",
    }
}
/// The freedoms that carry the commit/push deny patterns (claude.py:121).
pub(super) fn denies(freedom: Freedom) -> bool {
    matches!(freedom, Freedom::ReadOnly | Freedom::WriteInRepo)
}
pub(super) fn allowed(freedom: Freedom) -> Option<&'static str> {
    (freedom == Freedom::Publish).then_some(PUBLISH_ALLOWED)
}

/// claude.py `_common` without argv[0]. An empty model adds no `--model` (claude.py:838).
pub(super) fn common(options: &LaunchOptions) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-mode",
        permission_mode(options.freedom),
    ]
    .iter()
    .map(|s| (*s).into())
    .collect();
    if denies(options.freedom) {
        args.extend(["--disallowedTools".into(), DISALLOWED_TOOLS.into()]);
    }
    if let Some(allowed) = allowed(options.freedom) {
        args.extend(["--allowedTools".into(), allowed.into()]);
    }
    if let Some(cap) = options.max_turns {
        args.extend(["--max-turns".into(), cap.as_decimal()]);
    }
    if let Some(model) = options.model.as_deref().filter(|m| !m.is_empty()) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = options.reasoning_effort {
        args.extend(["--effort".into(), effort.as_str().into()]);
    }
    args
}
