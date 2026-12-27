//! Escalation refused by `codex exec` under approval policy `never`; stderr is its only trace.
//! Evidence: HarflowMCP 3ce4b9d backends/codex_denials.py:23-29, 67-79 and classify_one.
use hf_domain::{
    stream_observation::{Denial, JsonText},
    text::py_is_whitespace,
};
use serde_json::json;
use std::borrow::Cow;

pub(super) const MAX_DENIALS: usize = 64;

const REFUSAL: &str = concat!(
    "ERROR codex_core::tools::router: error=approval policy is Never; reject command",
    " — you cannot ask for escalated permissions if the approval policy is Never"
);

pub(super) fn refused_escalation(line: &str) -> Option<Denial> {
    let stripped = strip_colours(line);
    let line = stripped.trim_end_matches(py_is_whitespace);
    if line != REFUSAL {
        let token_end = line.find(py_is_whitespace)?;
        let rest = line[token_end..].strip_prefix(' ')?;
        if token_end == 0 || rest.trim_start_matches(' ') != REFUSAL {
            return None;
        }
    }

    Some(Denial {
        tool_use_id: None,
        body: JsonText(
            json!({
                "tool_use_id": null,
                "tool_name": "escalation",
                "tool_input": {},
                "source": "stderr",
                "stderr_kind": "approval_policy_never",
                "denial_category": "approval_policy_never",
                "denial_remedy": concat!(
                    "This run could not ask for escalation (approval policy never). ",
                    "Start the task with caller_approvals (write_in_repo or publish, macOS, ",
                    "a qualified Codex version) so a caller can approve the exact command, ",
                    "or use a freedom that needs none."
                ),
                "classification_basis": {"evidence": "stderr_router_line"}
            })
            .to_string(),
        ),
    })
}

fn strip_colours(line: &str) -> Cow<'_, str> {
    let mut escapes = line.match_indices("\x1b[").peekable();
    if escapes.peek().is_none() {
        return Cow::Borrowed(line);
    }

    let mut stripped = String::with_capacity(line.len());
    let mut copied = 0;
    for (start, prefix) in escapes {
        let parameters = start + prefix.len();
        let end = parameters
            + line.as_bytes()[parameters..]
                .iter()
                .take_while(|&&byte| byte.is_ascii_digit() || byte == b';')
                .count();
        if line.as_bytes().get(end) == Some(&b'm') {
            stripped.push_str(&line[copied..start]);
            copied = end + 1;
        }
    }
    stripped.push_str(&line[copied..]);
    Cow::Owned(stripped)
}
