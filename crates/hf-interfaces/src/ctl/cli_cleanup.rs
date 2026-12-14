//! Refusal-only cleanup command syntax.
use super::{
    cli::{Parsed, UsageError},
    cli_scan::{Opt, Scan, error, scan},
};

pub(super) const WORKTREE_OPTIONS: [Opt; 1] = [Opt {
    flag: "--task-id",
    value: true,
}];
const SCRATCH_OPTIONS: [Opt; 2] = [
    Opt {
        flag: "--group",
        value: true,
    },
    Opt {
        flag: "--chain",
        value: true,
    },
];

pub(super) fn worktree(program: &str, parsed: &Scan) -> Result<Parsed, UsageError> {
    if parsed.value("--task-id").is_none() {
        return Err(error(
            program,
            "the following arguments are required: --task-id".into(),
        ));
    }
    Ok(Parsed::Cleanup {
        json: parsed.json,
        scratch: false,
    })
}

pub(super) fn scratch(args: &[String], mut extras: Vec<String>) -> Result<Parsed, UsageError> {
    const PARENT: &str = "harflow-ctl scratch";
    const CLEAN: &str = "harflow-ctl scratch clean";
    let mut index = 0;
    while let Some(token) = args.get(index) {
        let (name, explicit) = token
            .split_once('=')
            .map_or((token.as_str(), None), |(name, value)| (name, Some(value)));
        if token == "-h" || (name.len() > 2 && "--help".starts_with(name)) {
            if let Some(value) = explicit {
                return Err(error(
                    PARENT,
                    format!("argument --help: ignored explicit argument '{value}'"),
                ));
            }
            return Ok(Parsed::Help(Some("scratch")));
        }
        if !token.starts_with('-') || token == "-" {
            break;
        }
        extras.push(token.clone());
        index += 1;
    }
    let Some(first) = args.get(index) else {
        return Err(error(
            PARENT,
            "the following arguments are required: scratch_command".into(),
        ));
    };
    if first != "clean" {
        return Err(error(
            PARENT,
            format!(
                "argument scratch_command: invalid choice: '{}' (choose from 'clean')",
                first
            ),
        ));
    }
    let parsed = scan(CLEAN, &SCRATCH_OPTIONS, &args[index + 1..])?;
    if parsed.help {
        return Ok(Parsed::Help(Some("scratch clean")));
    }
    if parsed.value("--group").is_none() && parsed.value("--chain").is_none() {
        return Err(error(
            CLEAN,
            "one of the arguments --group --chain is required".into(),
        ));
    }
    extras.extend(parsed.positionals);
    extras.extend(parsed.extras);
    if !extras.is_empty() {
        return Err(error(
            "harflow-ctl",
            format!("unrecognized arguments: {}", extras.join(" ")),
        ));
    }
    Ok(Parsed::Cleanup {
        json: parsed.json,
        scratch: true,
    })
}

pub(super) fn help(command: &str) -> Option<&'static str> {
    Some(match command {
        "worktree-remove" => concat!(
            "usage: harflow-ctl worktree-remove [-h] --task-id TASK_ID [--json]\n\n",
            "Worktree removal is unavailable.\n\noptions:\n",
            "  -h, --help         show this help message and exit\n",
            "  --task-id TASK_ID  Creating task ID or root workflow run ID\n",
            "  --json\n"
        ),
        "scratch" => concat!(
            "usage: harflow-ctl scratch [-h] {clean} ...\n\n",
            "Shared scratch cleanup is unavailable.\n\npositional arguments:\n",
            "  {clean}\n    clean    request shared scratch cleanup\n\n",
            "options:\n  -h, --help  show this help message and exit\n"
        ),
        "scratch clean" => concat!(
            "usage: harflow-ctl scratch clean [-h] (--group GROUP | --chain CHAIN) [--json]\n\n",
            "Shared scratch cleanup is unavailable.\n\noptions:\n",
            "  -h, --help     show this help message and exit\n",
            "  --group GROUP  the exact group name\n",
            "  --chain CHAIN  the chain id\n  --json\n"
        ),
        _ => return None,
    })
}
