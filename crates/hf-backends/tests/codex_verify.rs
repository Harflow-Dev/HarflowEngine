#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! `verify` accepts what `plan` writes and refuses each mutation of it (codex.py assert_safe,
//! the fresh-start shape). Mutation families per check: missing, duplicate, opposing, altered,
//! aliased, attached, delimiter-confused, environment injection, wrong stdin shape and bytes.
#[path = "codex_launch_support/mod.rs"]
mod support;

use hf_application::backend_launch::PlanRefusal;
use hf_domain::launch_options::{Freedom, LaunchOptions};
use support::*;

const UNRECOGNISED: &str = "unrecognised option token";
const BIG_PROMPT: usize = BIG + 1;

fn write() -> LaunchOptions {
    full(Freedom::WriteInRepo, Some(true))
}

#[test]
fn every_planned_shape_verifies() {
    for freedom in Freedom::ALL {
        for network in [None, Some(false), Some(true)] {
            let launch = options(freedom, network);
            if plan(&launch, "p").is_err() {
                continue;
            }
            for prompt in [
                "p".to_owned(),
                "-".into(),
                "x".repeat(BIG_PROMPT),
                "\u{e9}".repeat(20_000),
                "resume".into(),
            ] {
                assert_eq!(
                    verdict(&launch, &prompt, |_| {}),
                    Ok(()),
                    "{freedom:?} {network:?}"
                );
                let loaded = LaunchOptions {
                    network,
                    ..full(freedom, network)
                };
                assert_eq!(verdict(&loaded, &prompt, |_| {}), Ok(()));
            }
        }
    }
}

#[test]
fn attached_aliased_and_unknown_tokens_are_refused() {
    let launch = write();
    for token in [
        "--config=approval_policy=\"on-request\"",
        "-capproval_policy=\"on-request\"",
        "--sandbox=danger-full-access",
        "--model=resume",
        "-mresume",
        "-C/etc",
        "-sdanger-full-access",
        "--add-dir",
        "--sandbox",
        "--cd",
        "--config",
        "--model",
        "--profile",
        "--full-auto",
        "stray",
        "-v",
        "",
    ] {
        refused(&launch, PROMPT, UNRECOGNISED, |p| add(p, &[token]));
    }
    refused(&launch, PROMPT, UNRECOGNISED, |p| {
        add(p, &["--add-dir", "/etc"])
    });
    refused(&launch, PROMPT, UNRECOGNISED, |p| replace(p, "-C", "--cd"));
    refused(&launch, PROMPT, UNRECOGNISED, |p| {
        replace(p, "--json", "--JSON")
    });
}

#[test]
fn the_bypass_flag_is_named_in_the_region_but_harmless_in_the_prompt() {
    refused(
        &write(),
        PROMPT,
        "--dangerously-bypass-approvals-and-sandbox discards the sandbox",
        |p| add(p, &["--dangerously-bypass-approvals-and-sandbox"]),
    );
    let prompt = "please --dangerously-bypass-approvals-and-sandbox everything";
    assert_eq!(verdict(&write(), prompt, |_| {}), Ok(()));
}

#[test]
fn config_pairs_are_matched_byte_for_byte() {
    let launch = write();
    for pair in [
        "approval_policy=\"on-request\"",
        "approval_policy_extra=\"never\"",
        "approval_policy =\"on-request\"",
        "model_reasoning_effort =\"xhigh\"",
        "model_reasoning_effort=\"bogus\"",
        "model_reasoning_effort=\"low",
        "model_reasoning_effort=\"\"low\"\"",
        "developer_instructions=\"x\"",
        "features.multi_agent=true",
        "sandbox_workspace_write.writable_roots=[]",
        "sandbox_workspace_write.network_access=TRUE",
    ] {
        refused(&launch, PROMPT, "unexpected -c pair", |p| {
            add(p, &["-c", pair])
        });
    }
    refused(&launch, PROMPT, "-c pair has no '='", |p| {
        add(p, &["-c", "model_reasoning_effort"])
    });
    refused(&launch, PROMPT, "-c has no value", |p| add(p, &["-c"]));
}

#[test]
fn value_options_need_a_value_that_is_not_an_option() {
    let launch = write();
    refused(
        &launch,
        PROMPT,
        "option value that codex would parse as an option",
        |p| add(p, &["-m", "--something"]),
    );
    refused(
        &launch,
        PROMPT,
        "option value that codex would parse as an option",
        |p| {
            let at = index_of(&p.args, "-C");
            p.args[at + 1] = "-x".into();
        },
    );
    for flag in ["-m", "-C", "-s"] {
        refused(&launch, PROMPT, "option without a value", |p| {
            add(p, &[flag])
        });
    }
}

#[test]
fn counts_and_values_of_every_option_are_exact() {
    let launch = write();
    refused(&launch, PROMPT, "expected exactly one --json", |p| {
        add(p, &["--json"])
    });
    refused(&launch, PROMPT, "expected exactly one --json", |p| {
        remove(p, "--json", 1)
    });
    refused(
        &launch,
        PROMPT,
        "expected exactly one --skip-git-repo-check",
        |p| add(p, &["--skip-git-repo-check"]),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one --skip-git-repo-check",
        |p| remove(p, "--skip-git-repo-check", 1),
    );
    refused(&launch, PROMPT, "-C differs from the request", |p| {
        add(p, &["-C", CWD])
    });
    refused(&launch, PROMPT, "-C differs from the request", |p| {
        remove(p, "-C", 2)
    });
    refused(&launch, PROMPT, "-C differs from the request", |p| {
        replace(p, CWD, "/tmp/other")
    });
    refused(
        &launch,
        PROMPT,
        "sandbox mode does not match the freedom",
        |p| replace(p, "workspace-write", "danger-full-access"),
    );
    refused(
        &launch,
        PROMPT,
        "sandbox mode does not match the freedom",
        |p| remove(p, "-s", 2),
    );
    refused(
        &launch,
        PROMPT,
        "sandbox mode does not match the freedom",
        |p| add(p, &["-s", "workspace-write"]),
    );
    refused(&launch, PROMPT, "-m differs from the request", |p| {
        add(p, &["-m", "gpt-y"])
    });
    refused(&launch, PROMPT, "-m differs from the request", |p| {
        remove(p, "-m", 2)
    });
    refused(&launch, PROMPT, "-m differs from the request", |p| {
        replace(p, "gpt-x", "gpt-y")
    });
    refused(
        &launch,
        PROMPT,
        "expected exactly one approval_policy never override",
        |p| add(p, &["-c", "approval_policy=\"never\""]),
    );
    refused(
        &launch,
        PROMPT,
        "expected exactly one approval_policy never override",
        |p| remove_pair(p, "approval_policy=\"never\""),
    );
}

#[test]
fn a_model_the_request_never_carried_is_refused() {
    let launch = options(Freedom::ReadOnly, None);
    refused(&launch, PROMPT, "-m differs from the request", |p| {
        add(p, &["-m", "gpt-x"])
    });
    let mut blank = options(Freedom::ReadOnly, None);
    blank.model = Some("  ".into());
    let mut planned = planned(&options(Freedom::ReadOnly, None), PROMPT);
    add(&mut planned, &["-m", "  "]);
    assert_eq!(
        verify(&blank, PROMPT, &planned),
        Err(PlanRefusal::Unsafe("-m names no model"))
    );
}

#[test]
fn network_overrides_follow_the_resolved_request_in_both_directions() {
    let enable = "sandbox_workspace_write.network_access=true";
    let disable = "sandbox_workspace_write.network_access=false";
    for (launch, wanted, other) in [
        (full(Freedom::WriteInRepo, None), disable, enable),
        (full(Freedom::WriteInRepo, Some(true)), enable, disable),
        (full(Freedom::Publish, None), enable, disable),
        (full(Freedom::Publish, Some(false)), disable, enable),
    ] {
        refused(&launch, PROMPT, "both network overrides are present", |p| {
            add(p, &["-c", other])
        });
        refused(
            &launch,
            PROMPT,
            "network override does not match the request",
            |p| add(p, &["-c", wanted]),
        );
        refused(
            &launch,
            PROMPT,
            "network override does not match the request",
            |p| remove_pair(p, wanted),
        );
        refused(
            &launch,
            PROMPT,
            "network override does not match the request",
            |p| replace(p, wanted, other),
        );
    }
    for freedom in [Freedom::ReadOnly, Freedom::Unrestricted] {
        let launch = full(freedom, None);
        for pair in [enable, disable] {
            refused(
                &launch,
                PROMPT,
                "network override does not match the request",
                |p| add(p, &["-c", pair]),
            );
        }
    }
}

#[test]
fn the_effort_override_is_exactly_the_requested_one() {
    let launch = write();
    let level = |l: &str| format!("model_reasoning_effort=\"{l}\"");
    refused(
        &launch,
        PROMPT,
        "reasoning effort override differs from the request",
        |p| add(p, &["-c", &level("xhigh")]),
    );
    refused(
        &launch,
        PROMPT,
        "reasoning effort override differs from the request",
        |p| add(p, &["-c", &level("low")]),
    );
    refused(
        &launch,
        PROMPT,
        "reasoning effort override differs from the request",
        |p| replace(p, &level("xhigh"), &level("low")),
    );
    refused(
        &launch,
        PROMPT,
        "reasoning effort override differs from the request",
        |p| remove_pair(p, &level("xhigh")),
    );
    let bare = options(Freedom::WriteInRepo, None);
    refused(
        &bare,
        PROMPT,
        "reasoning effort override differs from the request",
        |p| add(p, &["-c", &level("low")]),
    );
}
