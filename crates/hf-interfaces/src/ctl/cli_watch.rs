//! Arguments and canonical help for the bounded task-list wait.
use super::{
    cli::{PROGRAM, Parsed, UsageError},
    cli_scan::{Opt, error, int_option, scan_watch},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchArgs {
    pub json: bool,
    pub cursor: Option<String>,
    pub wait_seconds: i64,
}
const OPTIONS: [Opt; 2] = [
    Opt {
        flag: "--cursor",
        value: true,
    },
    Opt {
        flag: "--wait-seconds",
        value: true,
    },
];
pub(super) fn parse(
    program: &str,
    rest: &[String],
    mut extras: Vec<String>,
) -> Result<Parsed, UsageError> {
    let parsed = scan_watch(program, &OPTIONS, rest)?;
    if parsed.help {
        return Ok(Parsed::Help(Some("task-list-watch")));
    }
    extras.extend(parsed.extras.iter().cloned());
    if !extras.is_empty() {
        return Err(error(
            PROGRAM,
            format!("unrecognized arguments: {}", extras.join(" ")),
        ));
    }
    if !parsed.json {
        return Err(error(PROGRAM, "task-list-watch requires --json".into()));
    }
    let wait_seconds = parsed
        .value("--wait-seconds")
        .map(|raw| int_option(program, "--wait-seconds", raw))
        .transpose()?
        .unwrap_or(30);
    if !(0..=30).contains(&wait_seconds) {
        return Err(error(PROGRAM, "--wait-seconds must be 0..30".into()));
    }
    Ok(Parsed::Watch(WatchArgs {
        json: parsed.json,
        cursor: parsed.value("--cursor").map(str::to_string),
        wait_seconds,
    }))
}
pub(super) fn help() -> String {
    concat!(
        "usage: harflow-ctl task-list-watch [-h] [--cursor CURSOR]\n",
        "                                   [--wait-seconds WAIT_SECONDS] [--json]\n\n",
        "options:\n",
        "  -h, --help            show this help message and exit\n",
        "  --cursor CURSOR       opaque boundary from a previous\n",
        "                        baseline/changed/timeout/reset\n",
        "  --wait-seconds WAIT_SECONDS\n",
        "                        wait ceiling 0..30 (default 30); ignored without\n",
        "                        --cursor\n",
        "  --json                required\n",
    )
    .into()
}

/// argparse resolves known options before negative numbers and its ASCII-space fallback.
/// Unknown dash-prefixed tokens containing a space can be separated option values.
pub(super) fn option_like(token: &str) -> bool {
    if recognized_option(token) {
        return true;
    }
    let decimal = |text: &str| {
        text.chars()
            .all(|ch| hf_domain::ctl::py_int::parse(&ch.to_string()).is_some())
    };
    let negative = token.strip_prefix('-').is_some_and(|body| {
        let body = body.strip_suffix('\n').unwrap_or(body);
        match body.split_once('.') {
            Some((whole, fraction)) => !fraction.is_empty() && decimal(whole) && decimal(fraction),
            None => !body.is_empty() && decimal(body),
        }
    });
    token.starts_with('-') && token != "-" && !negative && !token.contains(' ')
}

fn recognized_option(token: &str) -> bool {
    if token.starts_with("-h") {
        return true;
    }
    let Some(body) = token.strip_prefix("--") else {
        return false;
    };
    let name = body.split_once('=').map_or(body, |(name, _)| name);
    !name.is_empty()
        && OPTIONS
            .iter()
            .map(|option| option.flag)
            .chain(["--json", "--help"])
            .any(|flag| {
                flag.strip_prefix("--")
                    .is_some_and(|flag| flag.starts_with(name))
            })
}
