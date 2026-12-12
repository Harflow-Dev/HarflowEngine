//! The literal tables and character classes of the `allowed_commands` grammar.

pub(super) const MAX_LAUNCHER_DEPTH: usize = 2;
pub(super) const LAUNCHERS: [&str; 4] = ["npx", "uvx", "bunx", "pnpx"];
pub(super) const DIR_OPTIONS: [&str; 5] = ["--cwd", "--directory", "--dir", "--prefix", "-C"];
pub(super) const DIR_OPTIONS_SORTED: &str = "--cwd, --dir, --directory, --prefix, -C";
pub(super) const REFUSED_MODULES: [&str; 9] = [
    "code", "codeop", "pdb", "runpy", "cProfile", "profile", "trace", "timeit", "idlelib",
];
pub(super) const YARN_BUILTINS: [&str; 8] = [
    "create",
    "global",
    "workspace",
    "workspaces",
    "plugin",
    "set",
    "config",
    "init",
];
pub(super) const FIND_REFUSED: [&str; 9] = [
    "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf", "-fls",
];
/// Exact-only programs that write to the filesystem.
const PATH_SENSITIVE: &str = "cp mv tee install touch mkdir truncate dd diskutil chmod chown chflags rm rmdir shred unlink ln";
/// Subcommand pairs `gh` accepts at publish, sorted.
pub(super) const GH_PAIRS: [(&str, &str); 10] = [
    ("pr", "checks"),
    ("pr", "create"),
    ("pr", "list"),
    ("pr", "status"),
    ("pr", "view"),
    ("run", "list"),
    ("run", "view"),
    ("run", "watch"),
    ("workflow", "run"),
    ("workflow", "view"),
];

const REFUSED_GROUPS: [(&str, &str); 6] = [
    (
        "a shell or command evaluator",
        "bash sh zsh dash ksh fish csh tcsh env exec eval command builtin source pwsh nu xonsh busybox toybox",
    ),
    (
        "privilege escalation or remote execution",
        "sudo doas su ssh ssh-agent scp rsync",
    ),
    (
        "a wrapper that runs other commands",
        "nohup nice timeout time watch xargs parallel arch caffeinate chroot setsid stdbuf unbuffer script sandbox-exec flock ionice taskset strace dtruss gdb lldb tmux screen valgrind cross-env direnv",
    ),
    (
        "a program that evaluates code",
        "osascript open awk gawk mawk nawk sed perl ruby php lua tclsh expect java jshell swift irb Rscript vim vi nvim ex ed emacs nano",
    ),
    (
        "a program that changes system state or other processes",
        "crontab launchctl defaults security kill pkill killall",
    ),
    (
        "container, remote and flake launchers are not supported",
        "docker podman kubectl nix",
    ),
];

pub(super) fn refused_reason(program: &str) -> Option<&'static str> {
    REFUSED_GROUPS
        .iter()
        .find(|(_, names)| names.split(' ').any(|name| name == program))
        .map(|(reason, _)| *reason)
}

pub(super) fn path_sensitive(program: &str) -> bool {
    PATH_SENSITIVE.split(' ').any(|name| name == program) || program.starts_with("mkfs")
}

/// One program that owns subcommands.
pub(super) struct Owner {
    pub launchers: &'static [&'static str],
    pub builtins: &'static [&'static [&'static str]],
    pub scripts: &'static [&'static str],
    /// A bare token is a binary to launch.
    pub bins: bool,
}

const fn owner(
    launchers: &'static [&'static str],
    builtins: &'static [&'static [&'static str]],
    scripts: &'static [&'static str],
    bins: bool,
) -> Owner {
    Owner {
        launchers,
        builtins,
        scripts,
        bins,
    }
}

pub(super) fn owner_of(program: &str) -> Option<Owner> {
    Some(match program {
        "uv" => owner(
            &["run"],
            &[&["sync"], &["lock"], &["build"], &["pip", "install"]],
            &[],
            false,
        ),
        "npm" => owner(
            &["exec", "x"],
            &[&["test"], &["install"], &["ci"]],
            &["run"],
            false,
        ),
        "pnpm" => owner(
            &["exec", "dlx"],
            &[&["install"], &["i"], &["test"], &["t"]],
            &["run"],
            false,
        ),
        "yarn" => owner(&["exec", "dlx"], &[&["install"], &["test"]], &["run"], true),
        "pipx" => owner(&["run"], &[], &[], false),
        "poetry" => owner(&["run"], &[&["install"], &["build"]], &[], false),
        "bundle" => owner(&["exec"], &[&["install"]], &[], false),
        "mise" => owner(&["exec", "x"], &[&["install"]], &[], false),
        "asdf" => owner(&["exec"], &[], &[], false),
        "pdm" => owner(&["run"], &[&["install"]], &[], false),
        "hatch" => owner(&["run"], &[&["build"]], &[], false),
        "pipenv" => owner(&["run"], &[&["install"]], &[], false),
        "conda" => owner(&["run"], &[], &[], false),
        "pixi" => owner(&["run"], &[&["install"]], &[], false),
        "rye" => owner(&["run"], &[&["sync"], &["build"]], &[], false),
        _ => return None,
    })
}

pub(super) fn is_allowed_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || " _./:=@%+*-".contains(ch)
}

/// `[a-z0-9][a-z0-9._+-]*`
pub(super) fn is_program(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._+-".contains(c))
}

/// `--[A-Za-z0-9][A-Za-z0-9_-]*`
pub(super) fn is_option(text: &str) -> bool {
    text.strip_prefix("--").is_some_and(|rest| {
        let mut chars = rest.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

fn identifier(part: &str) -> bool {
    let mut chars = part.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Dotted Python identifiers.
pub(super) fn is_module(text: &str) -> bool {
    text.split('.').all(identifier)
}

/// `[A-Za-z0-9_./+-]*\.(py|js|mjs|cjs|ts|mts|cts|jsx|tsx)`
pub(super) fn is_script(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_./+-".contains(c))
        && ["py", "js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx"]
            .iter()
            .any(|ext| {
                text.strip_suffix(ext)
                    .is_some_and(|head| head.ends_with('.'))
            })
}

/// `\d*(\.\d+)*`
fn version_tail(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.is_empty()
        || rest.strip_prefix('.').is_some_and(|tail| {
            tail.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// `(python|pypy)\d*(\.\d+)*`
pub(super) fn is_python(text: &str) -> bool {
    ["python", "pypy"]
        .iter()
        .any(|name| text.strip_prefix(name).is_some_and(version_tail))
}

/// `(python|pypy|node)\d*(\.\d+)*|nodejs|deno|bun|tsx|ts-node`
pub(super) fn is_interpreter(text: &str) -> bool {
    ["python", "pypy", "node"]
        .iter()
        .any(|name| text.strip_prefix(name).is_some_and(version_tail))
        || ["nodejs", "deno", "bun", "tsx", "ts-node"].contains(&text)
}

/// `[A-Za-z0-9][A-Za-z0-9_/-]*` without empty, `.` or `..` parts.
pub(super) fn is_git_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '/' || c == '-')
        && text
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}
