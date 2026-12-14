use super::ctl_workflow_support::{Ran, Scratch};
use super::support::*;
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    process::{Command, Stdio},
};

#[test]
fn selectors_are_required_and_exclusive_before_markers_or_state_resolution() {
    let scratch = Scratch::new("cleanup-parser-first");
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["worktree-remove", "--json"],
            "harflow-ctl worktree-remove",
            "the following arguments are required: --task-id",
        ),
        (
            &["scratch", "clean", "--json"],
            "harflow-ctl scratch clean",
            "one of the arguments --group --chain is required",
        ),
        (
            &["scratch", "clean", "--chain", "c", "--group", "g", "--json"],
            "harflow-ctl scratch clean",
            "argument --group: not allowed with argument --chain",
        ),
        (
            &["scratch", "clean", "--group", "g", "--chain", "c", "--json"],
            "harflow-ctl scratch clean",
            "argument --chain: not allowed with argument --group",
        ),
        (
            &["scratch", "--help=value", "--json"],
            "harflow-ctl scratch",
            "argument --help: ignored explicit argument 'value'",
        ),
        (
            &["scratch", "--hel=value", "--json"],
            "harflow-ctl scratch",
            "argument --help: ignored explicit argument 'value'",
        ),
        (
            &["scratch", "--help=value", "clean", "--help", "--json"],
            "harflow-ctl scratch",
            "argument --help: ignored explicit argument 'value'",
        ),
        (
            &["scratch", "--hel=value", "clean", "--help", "--json"],
            "harflow-ctl scratch",
            "argument --help: ignored explicit argument 'value'",
        ),
    ];
    for (args, program, message) in cases {
        let ran = run(&scratch, args, &[("HARFLOW_TASK_ID", "")]);
        assert_usage(&ran, program, message);
        assert!(!scratch.root().exists(), "syntax failure created state");
    }

    let scratch = Scratch::new("cleanup-unmarked-invalid-help");
    let ran = run(&scratch, &["scratch", "--help=value"], &[]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stdout.is_empty(), "{ran:?}");
    assert_eq!(
        ran.stderr,
        "harflow-ctl scratch: error: argument --help: ignored explicit argument 'value'\n"
    );
    assert!(!scratch.root().exists(), "syntax failure created state");
}

#[test]
fn command_local_help_matches_supported_cleanup_syntax_without_resolving_state() {
    let scratch = Scratch::new("cleanup-help");
    let cases: &[(&[&str], &str)] = &[
        (
            &["worktree-remove", "--help"],
            concat!(
                "usage: harflow-ctl worktree-remove [-h] --task-id TASK_ID [--json]\n\n",
                "Worktree removal is unavailable.\n\noptions:\n",
                "  -h, --help         show this help message and exit\n",
                "  --task-id TASK_ID  Creating task ID or root workflow run ID\n",
                "  --json\n"
            ),
        ),
        (
            &["scratch", "--help"],
            concat!(
                "usage: harflow-ctl scratch [-h] {clean} ...\n\n",
                "Shared scratch cleanup is unavailable.\n\n",
                "positional arguments:\n  {clean}\n",
                "    clean    request shared scratch cleanup\n\n",
                "options:\n  -h, --help  show this help message and exit\n"
            ),
        ),
        (
            &["scratch", "clean", "--help"],
            concat!(
                "usage: harflow-ctl scratch clean [-h] (--group GROUP | --chain CHAIN) [--json]\n\n",
                "Shared scratch cleanup is unavailable.\n\noptions:\n",
                "  -h, --help     show this help message and exit\n",
                "  --group GROUP  the exact group name\n",
                "  --chain CHAIN  the chain id\n  --json\n"
            ),
        ),
    ];
    for (args, expected) in cases {
        let ran = run(&scratch, args, &[]);
        assert_eq!(ran.code, 0, "{ran:?}");
        assert_eq!(ran.stdout, *expected, "{args:?}");
        assert!(ran.stderr.is_empty(), "{ran:?}");
        assert!(!scratch.root().exists(), "help created state");
    }
}

#[test]
fn canonical_markers_refuse_each_command_before_opening_a_missing_root() {
    let scratch = Scratch::new("cleanup-markers");
    let invocations: &[(&[&str], &str)] = &[
        (
            &["worktree-remove", "--task-id", TASK_ID],
            "remove a task or workflow worktree",
        ),
        (
            &["scratch", "clean", "--group", "group"],
            "clean a shared scratch folder",
        ),
        (
            &["scratch", "clean", "--chain", TASK_ID],
            "clean a shared scratch folder",
        ),
    ];
    for (args, verb) in invocations {
        for key in ["HARFLOW_TASK_ID", "PB_TASK_ID", "HARFLOW_DEPTH", "PB_DEPTH"] {
            for value in ["", "malformed marker"] {
                let ran = run_marked(&scratch, args, key, value);
                assert_refusal(&ran, "agent_caller", &marker_message(verb));
                assert!(!scratch.root().exists(), "{key}={value:?} created root");
            }
        }
    }
}

#[test]
fn non_unicode_marker_refuses_before_root_resolution() {
    let scratch = Scratch::new("cleanup-marker-bytes");
    let args = ["worktree-remove", "--task-id", TASK_ID, "--json"];
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(args)
        .current_dir(scratch.base.join("work"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", scratch.root())
        .env("PB_DEPTH", OsString::from_vec(vec![b'x', 0xff]))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let ran = Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    };
    assert_refusal(
        &ran,
        "agent_caller",
        &marker_message("remove a task or workflow worktree"),
    );
    assert!(!scratch.root().exists());
}
