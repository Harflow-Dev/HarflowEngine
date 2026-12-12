//! The provisional production backend table: the capabilities the Python reference reports
//! for its six backends. R12 owns the real table and the Unicode category table; the
//! `allowed_commands` grammar of claude and vibe is the application's `command_grammar`.
use hf_application::workflow::command_grammar::check_all;
use hf_application::workflow::ports::{BackendCatalog, BackendFacts, EffortSupport};
use hf_domain::ctl::text::py_repr;
use hf_domain::workflow::json::Json;
use hf_domain::workflow::vocab::Freedom;

struct Row {
    name: &'static str,
    turn_cap: bool,
    caller_approvals: bool,
    workflow_caller_approvals: bool,
    levels: &'static [&'static str],
}

const LEVELS: &[&str] = &["low", "medium", "high", "xhigh"];

const ROWS: [Row; 6] = [
    Row {
        name: "antigravity",
        turn_cap: false,
        caller_approvals: false,
        workflow_caller_approvals: false,
        levels: &["low", "medium", "high"],
    },
    Row {
        name: "claude",
        turn_cap: true,
        caller_approvals: true,
        workflow_caller_approvals: true,
        levels: LEVELS,
    },
    Row {
        name: "codex",
        turn_cap: false,
        caller_approvals: true,
        workflow_caller_approvals: false,
        levels: LEVELS,
    },
    Row {
        name: "cursor",
        turn_cap: false,
        caller_approvals: false,
        workflow_caller_approvals: false,
        levels: &[],
    },
    Row {
        name: "opencode",
        turn_cap: false,
        caller_approvals: false,
        workflow_caller_approvals: false,
        levels: LEVELS,
    },
    Row {
        name: "vibe",
        turn_cap: true,
        caller_approvals: true,
        workflow_caller_approvals: false,
        levels: &[],
    },
];

const MAX_PATTERNS: usize = 16;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_TOTAL_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, Default)]
pub struct HostBackends;

fn controlled(pattern: &str) -> bool {
    pattern
        .chars()
        .any(|ch| ch.is_control() || ch == '\u{2028}' || ch == '\u{2029}')
}

/// `command_grants.check_bounds`: shape and size only.
fn bounds(patterns: &Json) -> Result<Vec<String>, String> {
    let Json::Array(items) = patterns else {
        return Err("allowed_commands must be a list of strings".to_string());
    };
    if items.len() > MAX_PATTERNS {
        return Err(format!(
            "allowed_commands accepts at most {MAX_PATTERNS} patterns, got {}",
            items.len()
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut total = 0;
    for item in items {
        let Some(pattern) = item.as_str() else {
            return Err("allowed_commands entries must be strings".to_string());
        };
        let shown = py_repr(pattern);
        if pattern.is_empty() {
            return Err("allowed_commands entries must not be empty".to_string());
        }
        if pattern.trim() != pattern {
            return Err(format!(
                "allowed_commands pattern {shown} has leading or trailing whitespace"
            ));
        }
        if controlled(pattern) {
            return Err(format!(
                "allowed_commands pattern {shown} contains a control character"
            ));
        }
        let size = pattern.len();
        if size > MAX_PATTERN_BYTES {
            let head: String = pattern.chars().take(32).collect();
            return Err(format!(
                "allowed_commands pattern {}... is {size} bytes; the limit is {MAX_PATTERN_BYTES}",
                py_repr(&head)
            ));
        }
        if seen.contains(&pattern) {
            return Err(format!("allowed_commands pattern {shown} is duplicated"));
        }
        seen.push(pattern);
        total += size;
    }
    if total > MAX_TOTAL_BYTES {
        return Err(format!(
            "allowed_commands total size is {total} bytes; the limit is {MAX_TOTAL_BYTES}"
        ));
    }
    Ok(seen.into_iter().map(str::to_string).collect())
}

impl BackendCatalog for HostBackends {
    fn facts(&self, backend: &str) -> Option<BackendFacts> {
        ROWS.iter()
            .find(|row| row.name == backend)
            .map(|row| BackendFacts {
                name: row.name.to_string(),
                turn_cap: row.turn_cap,
                model_selection: true,
                caller_approvals: row.caller_approvals,
                workflow_caller_approvals: row.workflow_caller_approvals,
                effort: EffortSupport {
                    accepts_parameter: !row.levels.is_empty(),
                    levels: row
                        .levels
                        .iter()
                        .map(|level| (*level).to_string())
                        .collect(),
                },
            })
    }

    fn known(&self) -> Vec<String> {
        ROWS.iter().map(|row| row.name.to_string()).collect()
    }

    fn command_bounds(&self, patterns: &Json) -> Result<Vec<String>, String> {
        bounds(patterns)
    }

    fn check_allowed_commands(
        &self,
        backend: &str,
        patterns: &[String],
        freedom: Freedom,
    ) -> Result<(), String> {
        match backend {
            "claude" | "vibe" => check_all(patterns, freedom.as_str()),
            _ if patterns.is_empty() => Ok(()),
            _ => Err(format!(
                "allowed_commands is not qualified for the {backend} backend"
            )),
        }
    }

    /// Python's `backends.native.available()`: claude and codex expose a native subagent
    /// adapter only while their `RENAMED_NATIVE_QUALIFIED` flag is set, and the reference
    /// ships it disabled.
    fn native_subagents_available(&self) -> bool {
        false
    }
}
