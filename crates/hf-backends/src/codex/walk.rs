//! The strict option walk (codex.py `_parse_options`, 3ce4b9d:953-1027), for starts and resumes. Only
//! canonical space-separated options this adapter writes are accepted: attached forms, long
//! aliases, `--add-dir` and every `-c` literal outside the permitted set are
//! refused, because codex would honour a non-canonical form that a search would not see.
use super::argv::{APPROVAL_PAIR, NETWORK_DISABLE_PAIR, NETWORK_ENABLE_PAIR, effort_pair};
use hf_application::backend_launch::PlanRefusal;
use hf_domain::launch_options::ReasoningEffort;

pub(super) fn unsafe_(reason: &'static str) -> PlanRefusal {
    PlanRefusal::Unsafe(reason)
}
const BOOLEAN_FLAGS: [&str; 2] = ["--json", "--skip-git-repo-check"];
const VALUE_FLAGS: [&str; 3] = ["-C", "-s", "-m"];

/// codex.py `PERMITTED_C_PAIRS`, matched byte for byte rather than parsed.
fn permitted(pair: &str) -> bool {
    pair == APPROVAL_PAIR
        || pair == NETWORK_ENABLE_PAIR
        || pair == NETWORK_DISABLE_PAIR
        || ReasoningEffort::ALL.iter().any(|e| effort_pair(*e) == pair)
}

pub(super) struct Seen<'a>(Vec<(&'a str, &'a str)>);
impl<'a> Seen<'a> {
    /// The options, and whether the region ends in the `resume` subcommand.
    pub(super) fn walk(region: &'a [String]) -> Result<(Self, bool), PlanRefusal> {
        let mut seen = Vec::new();
        let mut index = 0;
        while let Some(token) = region.get(index).map(String::as_str) {
            if token == "resume" {
                // Only examined at an option-start position, so `-m resume` is a model value.
                if index + 1 != region.len() {
                    return Err(unsafe_("resume must be the last token before `--`"));
                }
                return Ok((Self(seen), true));
            } else if BOOLEAN_FLAGS.contains(&token) {
                seen.push((token, ""));
                index += 1;
            } else if token == "-c" {
                let value = region.get(index + 1).ok_or(unsafe_("-c has no value"))?;
                if !value.contains('=') {
                    return Err(unsafe_("-c pair has no '='"));
                }
                if !permitted(value) {
                    return Err(unsafe_("unexpected -c pair"));
                }
                seen.push((token, value.as_str()));
                index += 2;
            } else if VALUE_FLAGS.contains(&token) {
                let value = region
                    .get(index + 1)
                    .ok_or(unsafe_("option without a value"))?;
                if value.starts_with('-') {
                    return Err(unsafe_("option value that codex would parse as an option"));
                }
                seen.push((token, value.as_str()));
                index += 2;
            } else {
                return Err(unsafe_("unrecognised option token"));
            }
        }
        Ok((Self(seen), false))
    }
    fn all(&self, flag: &str) -> Vec<&'a str> {
        self.0
            .iter()
            .filter(|(f, _)| *f == flag)
            .map(|(_, v)| *v)
            .collect()
    }
    /// How many times `flag` carries exactly `value`.
    pub(super) fn count(&self, flag: &str, value: &str) -> usize {
        self.all(flag).iter().filter(|v| **v == value).count()
    }
    /// `expected` is the one value the flag must carry, or `None` when it must be absent.
    pub(super) fn exactly(
        &self,
        flag: &str,
        expected: Option<&str>,
        why: &'static str,
    ) -> Result<(), PlanRefusal> {
        match (expected, self.all(flag).as_slice()) {
            (None, []) => Ok(()),
            (Some(want), [got]) if *got == want => Ok(()),
            _ => Err(unsafe_(why)),
        }
    }
    /// The `model_reasoning_effort` overrides: every permitted `-c` that is none of the others.
    pub(super) fn efforts(&self) -> Vec<String> {
        self.all("-c")
            .into_iter()
            .filter(|v| ![APPROVAL_PAIR, NETWORK_ENABLE_PAIR, NETWORK_DISABLE_PAIR].contains(v))
            .map(str::to_owned)
            .collect()
    }
}
