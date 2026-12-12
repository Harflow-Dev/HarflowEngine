//! Launcher prefixes (`npx`, `uv run`, ...) and interpreter operands.
use super::{
    Refusal,
    paths::check_path,
    refuse,
    tables::{
        DIR_OPTIONS, DIR_OPTIONS_SORTED, LAUNCHERS, REFUSED_MODULES, YARN_BUILTINS, is_module,
        is_python, is_script, owner_of,
    },
};
use hf_domain::ctl::text::py_repr;

/// Tokens consumed before a launched command (0 when the pattern launches nothing).
pub(super) fn launcher(literal: &[&str]) -> Result<usize, String> {
    let program = literal[0];
    if LAUNCHERS.contains(&program) {
        return Ok(1);
    }
    let Some(owner) = owner_of(program) else {
        return Ok(0);
    };
    let mut index = 1;
    while let Some(token) = literal.get(index).copied() {
        if DIR_OPTIONS.contains(&token) {
            let Some(value) = literal.get(index + 1) else {
                return refuse(format!("option {} needs a directory value", py_repr(token)));
            };
            check_path(value)?;
            index += 2;
        } else if let Some((head, value)) = token.split_once('=')
            && token.starts_with("--")
            && DIR_OPTIONS.contains(&head)
        {
            check_path(value)?;
            index += 1;
        } else if token.starts_with('-') {
            return refuse(format!(
                "option {} before the subcommand of {} is refused; only {DIR_OPTIONS_SORTED} with a path are accepted there",
                py_repr(token),
                py_repr(program)
            ));
        } else {
            break;
        }
    }
    let Some(sub) = literal.get(index).copied() else {
        return refuse(format!(
            "{} needs a literal subcommand after its directory options",
            py_repr(program)
        ));
    };
    if owner.launchers.contains(&sub) {
        return Ok(index + 1);
    }
    if program == "yarn" && sub == "node" {
        interpreter("node", &literal[index + 1..])?;
        return Ok(0);
    }
    if owner
        .builtins
        .iter()
        .any(|b| literal[index..].starts_with(b))
    {
        return Ok(0);
    }
    if owner.scripts.contains(&sub) {
        if !literal[index + 1..].iter().any(|t| !t.starts_with('-')) {
            return refuse(format!("{program} {sub} needs a literal script name"));
        }
        return Ok(0);
    }
    if owner.bins && !YARN_BUILTINS.contains(&sub) && sub != "node" {
        return Ok(index);
    }
    let mut allowed: Vec<&str> = owner
        .launchers
        .iter()
        .chain(owner.scripts)
        .copied()
        .chain(owner.builtins.iter().map(|b| b[0]))
        .collect();
    allowed.sort_unstable();
    allowed.dedup();
    refuse(format!(
        "{} subcommand {} is not accepted; accepted: {}",
        py_repr(program),
        py_repr(sub),
        allowed.join(", ")
    ))
}

pub(super) fn interpreter(program: &str, rest: &[&str]) -> Refusal {
    if let Some(first) = rest.first()
        && is_python(program)
        && *first == "-m"
    {
        let Some(module) = rest.get(1).filter(|m| is_module(m)) else {
            return refuse("`-m` needs a literal module name");
        };
        if REFUSED_MODULES.contains(&module.split('.').next().unwrap_or("")) {
            return refuse(format!(
                "module {} evaluates code or runs arbitrary scripts",
                py_repr(module)
            ));
        }
        return Ok(());
    }
    if let Some(first) = rest.first()
        && !first.starts_with('-')
        && is_script(first)
    {
        return Ok(());
    }
    refuse(format!(
        "interpreter {} is accepted only as `-m <module>` (Python) or `<script path with a script extension>`; no other option or subcommand may precede it",
        py_repr(program)
    ))
}
