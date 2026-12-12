//! Path-bearing operands and the closed exact Git grammar.
use super::{
    Refusal, refuse,
    tables::{is_git_name, is_option},
};
use hf_domain::ctl::text::py_repr;

/// Segments of a path; resolution against a repository is skipped (no repository).
pub(super) fn check_path(value: &str) -> Refusal {
    let mut segments: Vec<&str> = value.split('/').collect();
    if value.starts_with('/') {
        segments.remove(0);
    }
    if segments.last() == Some(&"") {
        segments.pop();
    }
    if segments.iter().any(|s| s.is_empty() || *s == "..") {
        return refuse(format!(
            "path {} has empty or `..` segments",
            py_repr(value)
        ));
    }
    Ok(())
}

pub(super) fn path(token: &str) -> Refusal {
    let mut value = token;
    let plain = || {
        refuse(format!(
            "token {} contains / but is not a plain path or --option=path",
            py_repr(token)
        ))
    };
    if token.starts_with("--")
        && let Some((head, tail)) = token.split_once('=')
    {
        if !is_option(head) {
            return refuse(format!(
                "token {} is not a plain --option=value",
                py_repr(token)
            ));
        }
        value = tail;
    } else if token.contains('/') && (token.starts_with('-') || token.contains('=')) {
        return plain();
    }
    if value.contains('/') && value.contains('=') {
        return plain();
    }
    if value.contains('/') || value == "." || value == ".." {
        check_path(value)?;
    }
    Ok(())
}

/// The operands of a program: every token a plain path, and an exact-only program's operands
/// contained as well.
pub(super) fn operands(program: &str, operands: &[&str], exact_only: bool) -> Refusal {
    for token in operands {
        path(token)?;
        if exact_only && !token.starts_with('-') {
            check_path(token)?;
            if program == "dd"
                && let Some((_, value)) = token.split_once('=')
            {
                check_path(value)?;
            }
        }
    }
    if exact_only {
        for token in operands {
            if token.starts_with('-') && !token.starts_with("--") && token.len() > 2 {
                check_path(&token[2..])?;
            } else if token.starts_with("--")
                && let Some((_, value)) = token.split_once('=')
            {
                check_path(value)?;
            }
        }
    }
    Ok(())
}

const GIT_FORMS: &str = "git is refused except exact fetch <remote> [branch], pull --ff-only <remote> <branch>, switch <branch>, switch -c <branch> [start], checkout -b <branch> [start], commit --no-edit, or merge --continue, optionally after one -C <contained path>";

/// Closed exact-command route; never an extensible Git prefix.
pub(super) fn git(tokens: &[&str], wildcard: bool) -> Refusal {
    if wildcard {
        return refuse("git is refused with wildcards; grants accept only exact commands");
    }
    let mut args = &tokens[1..];
    if args.first() == Some(&"-C") {
        if args.len() < 3 {
            return refuse("git -C needs one contained directory and a subcommand");
        }
        check_path(args[1])?;
        args = &args[2..];
    }
    let names = |values: &[&str]| values.iter().all(|v| is_git_name(v));
    let accepted = match args {
        ["fetch", rest @ ..] => matches!(rest.len(), 1 | 2) && names(rest),
        ["pull", "--ff-only", rest @ ..] => rest.len() == 2 && names(rest),
        ["switch", name] => is_git_name(name),
        ["switch", "-c", rest @ ..] => matches!(rest.len(), 1 | 2) && names(rest),
        ["checkout", "-b", rest @ ..] => matches!(rest.len(), 1 | 2) && names(rest),
        ["commit", "--no-edit"] | ["merge", "--continue"] => true,
        _ => false,
    };
    if accepted { Ok(()) } else { refuse(GIT_FORMS) }
}
