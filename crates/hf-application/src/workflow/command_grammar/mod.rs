//! The `allowed_commands` grammar shared by the claude and vibe backends, for the validation
//! that has no repository (`repo=None`: path segments are checked, resolution is skipped).
//! A best-effort guard against caller mistakes, not a security boundary. The refusal texts
//! are Python's.
mod launcher;
mod paths;
mod tables;

use hf_domain::ctl::text::py_repr;
use tables::{
    FIND_REFUSED, GH_PAIRS, MAX_LAUNCHER_DEPTH, is_allowed_char, is_interpreter, is_program,
    path_sensitive, refused_reason,
};

pub(super) type Refusal = Result<(), String>;

pub(super) fn refuse<T>(reason: impl Into<String>) -> Result<T, String> {
    Err(reason.into())
}

const GIT_REASON: &str = "git is refused outside the dedicated exact preparation grammar; aliases and arbitrary subcommands are unsupported";

/// Every pattern against the grammar at `freedom`; the first refusal names its pattern.
pub fn check_all(patterns: &[String], freedom: &str) -> Result<(), String> {
    for pattern in patterns {
        validate(pattern, freedom)?;
    }
    Ok(())
}

fn validate(pattern: &str, freedom: &str) -> Result<(), String> {
    check(pattern, freedom).map_err(|reason| {
        format!(
            "allowed_commands pattern {} refused: {reason}",
            py_repr(pattern)
        )
    })
}

fn check(pattern: &str, freedom: &str) -> Refusal {
    if !["write_in_repo", "publish"].contains(&freedom) {
        return refuse(format!(
            "allowed_commands is supported only at write_in_repo and publish, not {freedom}"
        ));
    }
    if let Some(bad) = pattern.chars().find(|c| !is_allowed_char(*c)) {
        return if bad == ',' {
            refuse("a comma would split the comma-joined --allowedTools value")
        } else {
            refuse(format!(
                "{} is not an allowed character (allowed: letters, digits, space and _ . / : = @ % + - *)",
                py_repr(&bad.to_string())
            ))
        };
    }
    if pattern.starts_with(' ') || pattern.ends_with(' ') || pattern.contains("  ") {
        return refuse("tokens must be separated by single spaces");
    }
    let tokens: Vec<&str> = pattern.split(' ').collect();
    check_tokens(&tokens, freedom, 0, false, None)
}

/// The tokens without the wildcard, and whether there was one.
fn wildcard<'a>(tokens: &[&'a str]) -> Result<(Vec<&'a str>, bool), String> {
    let joined: String = tokens.concat();
    if !joined.contains('*') {
        return Ok((tokens.to_vec(), false));
    }
    if joined.matches('*').count() != 1 {
        return refuse("at most one * is accepted");
    }
    let last = tokens[tokens.len() - 1];
    if last == "*" {
        if tokens.len() < 2 {
            return refuse("a wildcard cannot replace the program");
        }
        return Ok((tokens[..tokens.len() - 1].to_vec(), true));
    }
    if last.len() > 2
        && let Some(head) = last.strip_suffix(":*")
    {
        let mut literal = tokens[..tokens.len() - 1].to_vec();
        literal.push(head);
        return Ok((literal, true));
    }
    refuse(
        "* is accepted only as a separate final token (`cmd sub *`) or as the `:*` suffix (`cmd sub:*`), never inside a token; write `pytest:*` rather than `pytest*`",
    )
}

fn unanchored_wildcard(program: &str, literal: &[&str], launcher: Option<&str>) -> String {
    if let Some(launcher) = launcher {
        let example = format!("{launcher} {program} --noEmit -p .");
        return format!(
            "launched command {} takes no subcommand to anchor a wildcard; grant the exact command, for example `{example}`",
            py_repr(program)
        );
    }
    let options: Vec<&str> = literal[1..]
        .iter()
        .copied()
        .filter(|t| t.starts_with('-'))
        .collect();
    if options.is_empty() {
        return "a wildcard pattern needs a literal non-option token after the program (a subcommand or target, such as `make test:*`); option values are not parsed".to_string();
    }
    let example = format!("{program} {} test:*", options.join(" "));
    format!(
        "a wildcard pattern needs a literal non-option token after the program: a goal or subcommand must follow the options, for example `{example}`. Matching is a prefix, so the options have to appear in this order; option values are not parsed"
    )
}

fn check_tokens(
    tokens: &[&str],
    freedom: &str,
    depth: usize,
    lenient: bool,
    launcher_name: Option<&str>,
) -> Refusal {
    let (literal, has_wildcard) = wildcard(tokens)?;
    let program = literal[0];
    if !is_program(program) {
        return refuse(format!(
            "the program {} must be a lowercase bare name without a path, quotes or environment assignment",
            py_repr(program)
        ));
    }
    if program == "git" {
        if depth > 0 {
            return refuse("git is refused in launchers");
        }
        return paths::git(&literal, has_wildcard);
    }
    let prefix = launcher::launcher(&literal)?;
    if prefix > 0 {
        return launched(tokens, &literal, prefix, freedom, depth);
    }
    if tokens.contains(&"--") {
        return refuse("`--` is accepted only as a launcher separator");
    }
    if program.starts_with("git-") {
        return refuse(GIT_REASON);
    }
    if let Some(reason) = refused_reason(program) {
        return refuse(format!("{} is refused: {reason}", py_repr(program)));
    }
    program_rules(program, &literal, freedom)?;
    let operands = &literal[1..];
    if program == "cmake"
        && operands
            .iter()
            .any(|t| t.starts_with("-E") || t.starts_with("-P"))
    {
        return refuse("cmake -E and -P run commands and scripts");
    }
    if has_wildcard && !lenient && !operands.iter().any(|t| !t.starts_with('-')) {
        return refuse(unanchored_wildcard(program, &literal, launcher_name));
    }
    let exact_only = path_sensitive(program);
    if exact_only && has_wildcard {
        return refuse(format!(
            "{} writes to the filesystem and accepts only exact patterns",
            py_repr(program)
        ));
    }
    if program == "find" && (has_wildcard || operands.iter().any(|t| FIND_REFUSED.contains(t))) {
        return refuse(
            "find is refused with a wildcard or with -exec, -execdir, -ok, -okdir, -delete or file-writing actions",
        );
    }
    if is_interpreter(program) {
        launcher::interpreter(program, operands)?;
    }
    paths::operands(program, operands, exact_only)
}

/// Rules of individual programs: `gh` pairs and `make` targets.
fn program_rules(program: &str, literal: &[&str], freedom: &str) -> Refusal {
    if program == "gh" {
        if freedom != "publish" {
            return refuse("gh is refused below publish");
        }
        let pair = (
            literal.get(1).copied().unwrap_or(""),
            literal.get(2).copied().unwrap_or(""),
        );
        if literal.len() < 3 || !GH_PAIRS.contains(&pair) {
            let listed: Vec<String> = GH_PAIRS
                .iter()
                .map(|(a, b)| format!("gh {a} {b}"))
                .collect();
            return refuse(format!(
                "gh is accepted only as one of: {}",
                listed.join(", ")
            ));
        }
    }
    let operands = &literal[1..];
    if program == "make" {
        if operands.iter().all(|t| t.starts_with('-')) {
            return refuse("make needs a literal target");
        }
        if operands
            .iter()
            .any(|t| t.starts_with("-E") || t.starts_with("--eval"))
        {
            return refuse("make --eval and -E evaluate makefile text");
        }
    }
    Ok(())
}

/// A launcher and the command it launches, validated recursively.
fn launched(
    tokens: &[&str],
    literal: &[&str],
    prefix: usize,
    freedom: &str,
    depth: usize,
) -> Refusal {
    if depth >= MAX_LAUNCHER_DEPTH {
        return refuse(format!(
            "launchers may nest at most {MAX_LAUNCHER_DEPTH} deep"
        ));
    }
    let mut rest = &tokens[prefix..];
    if rest.is_empty() {
        return refuse("a launcher needs a launched command");
    }
    if rest[0].starts_with('-') {
        let Some(split) = rest.iter().position(|t| *t == "--") else {
            return refuse("launcher options must be followed by `--` and the launched command");
        };
        for token in &rest[..split] {
            paths::path(token)?;
        }
        rest = &rest[split + 1..];
        if rest.is_empty() {
            return refuse("a launcher needs a launched command after `--`");
        }
    }
    let program = literal[0];
    let yarn_bin = program == "yarn"
        && !tables::owner_of("yarn").is_some_and(|o| o.launchers.contains(&literal[prefix - 1]));
    check_tokens(rest, freedom, depth + 1, yarn_bin, Some(program))
}
