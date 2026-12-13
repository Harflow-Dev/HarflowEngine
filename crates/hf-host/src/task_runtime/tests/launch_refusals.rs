//! The owner derives the plan itself and refuses every binding that disagrees with it, before
//! its writer starts and before any agent exists.
use super::{
    harness::{Ctx, Script, WriterConfig, start_owner, with_case},
    launch_seed::{Tamper, build, prepare},
    serial_case,
};
use crate::task_runtime::Error;
use hf_domain::{
    launch_options::{Freedom, LaunchOptions, StdinShape, TurnCap},
    ownership::Phase,
};
use std::rc::Rc;

const PROMPT: &str = "Fix the parser in parser.rs.";

fn capped(freedom: Freedom, cap: i128) -> LaunchOptions {
    LaunchOptions {
        freedom,
        max_turns: TurnCap::new(cap),
        model: None,
        reasoning_effort: None,
        network: None,
    }
}
fn long_prompt() -> String {
    "L".repeat(40 * 1024)
}

/// Runs the owner start over the seed as it stands and asserts nothing was launched.
fn owner_refuses(ctx: &Ctx, seed: &super::harness::Seed) {
    let script = Rc::new(Script::default());
    let case = start_owner(ctx, seed, &WriterConfig::default(), &script, None);
    let (result, reply) = with_case(ctx, case, |case| case.runtime.initialize());
    assert!(matches!(result, Err(Error::Refused)), "{result:?}");
    // Neither a Started nor a NotStarted reached the dispatcher, and nothing was published.
    assert!(matches!(reply, Some(Err(_))), "{reply:?}");
    assert_eq!(ctx.fake.starts(), 0, "no agent was started");
    assert_eq!(seed.task_status(), None, "no task row");
    let evidence = seed.evidence();
    assert_eq!(
        (evidence.ownership.phase, evidence.revision),
        (Phase::Prepared, 0)
    );
    seed.assert_never_accepted();
}

fn refused_with(name: &str, options: &LaunchOptions, prompt: &str, tamper: &Tamper) {
    let _serial = serial_case();
    let ctx = Ctx::new(name);
    let seed = build(
        &ctx,
        "read,init,text,result,exit:0",
        options,
        prompt,
        tamper,
    );
    prepare(&seed).expect("T0 admits the tampered launch; only the owner can tell");
    owner_refuses(&ctx, &seed);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_invocation_digest_bound_to_other_arguments_is_refused() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::an_invocation_digest_bound_to_other_arguments_is_refused",
    );
    let options = capped(Freedom::WriteInRepo, 3);
    let other_cap = Tamper {
        digest_options: Some(capped(Freedom::WriteInRepo, 4)),
        ..Tamper::default()
    };
    refused_with("args-cap", &options, PROMPT, &other_cap);
    let other_freedom = Tamper {
        digest_options: Some(capped(Freedom::ReadOnly, 3)),
        ..Tamper::default()
    };
    refused_with("args-freedom", &options, PROMPT, &other_freedom);
    let mut with_model = capped(Freedom::WriteInRepo, 3);
    with_model.model = Some("sonnet".into());
    let other_model = Tamper {
        digest_options: Some(capped(Freedom::WriteInRepo, 3)),
        ..Tamper::default()
    };
    refused_with("args-model", &with_model, PROMPT, &other_model);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_first_checkpoints_fixed_invocation_digest_does_not_bind_a_declared_launch() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::the_first_checkpoints_fixed_invocation_digest_does_not_bind_a_declared_launch",
    );
    let legacy = Tamper {
        legacy_digest: true,
        ..Tamper::default()
    };
    refused_with("args-legacy", &capped(Freedom::Publish, 2), PROMPT, &legacy);
    refused_with(
        "args-legacy-pipe",
        &capped(Freedom::Publish, 2),
        &long_prompt(),
        &legacy,
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_declared_stdin_shape_that_the_prompt_does_not_produce_is_refused() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::a_declared_stdin_shape_that_the_prompt_does_not_produce_is_refused",
    );
    // A small capped prompt travels in argv: declaring a piped prompt is a different launch.
    let piped = Tamper {
        declared_shape: Some(StdinShape::PipeOnce),
        ..Tamper::default()
    };
    refused_with(
        "shape-pipe",
        &capped(Freedom::WriteInRepo, 2),
        PROMPT,
        &piped,
    );
    // A prompt over 32 KiB cannot be positional.
    let positional = Tamper {
        declared_shape: Some(StdinShape::Positional),
        ..Tamper::default()
    };
    refused_with(
        "shape-pos",
        &capped(Freedom::WriteInRepo, 2),
        &long_prompt(),
        &positional,
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn enforcement_that_differs_from_the_backends_disclosure_is_refused() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::enforcement_that_differs_from_the_backends_disclosure_is_refused",
    );
    let flipped = Tamper {
        enforcement: Some(|e| e.publish_attempts_allowed = !e.publish_attempts_allowed),
        ..Tamper::default()
    };
    refused_with(
        "enforce-publish",
        &capped(Freedom::WriteInRepo, 2),
        PROMPT,
        &flipped,
    );
    let mechanism = Tamper {
        enforcement: Some(|e| e.mechanism.push_str(" + extra")),
        ..Tamper::default()
    };
    refused_with(
        "enforce-mechanism",
        &capped(Freedom::ReadOnly, 2),
        &long_prompt(),
        &mechanism,
    );
    let caveat = Tamper {
        enforcement: Some(|e| {
            e.caveats.pop();
        }),
        ..Tamper::default()
    };
    refused_with(
        "enforce-caveat",
        &capped(Freedom::Publish, 2),
        PROMPT,
        &caveat,
    );
    let sandbox = Tamper {
        enforcement: Some(|e| e.os_enforced = true),
        ..Tamper::default()
    };
    refused_with(
        "enforce-sandbox",
        &capped(Freedom::WriteInRepo, 2),
        PROMPT,
        &sandbox,
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_prompt_that_differs_from_the_bound_bytes_is_refused_by_the_owner() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::a_prompt_that_differs_from_the_bound_bytes_is_refused_by_the_owner",
    );
    // Same length, one byte different: the digest binds the exact bytes in either shape.
    for (name, prompt) in [
        ("bytes-pos", PROMPT.to_owned()),
        ("bytes-pipe", long_prompt()),
    ] {
        let _serial = serial_case();
        let ctx = Ctx::new(name);
        let options = capped(Freedom::WriteInRepo, 2);
        let mut seed = build(
            &ctx,
            "read,init,text,result,exit:0",
            &options,
            &prompt,
            &Tamper::default(),
        );
        prepare(&seed).expect("T0");
        let mut altered = prompt.clone().into_bytes();
        altered[3] ^= 1;
        seed.intent.prompt = String::from_utf8(altered).unwrap();
        assert_eq!(seed.intent.prompt.len(), prompt.len());
        owner_refuses(&ctx, &seed);
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn t0_refuses_what_it_can_see_before_any_owner_exists() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_refusals::t0_refuses_what_it_can_see_before_any_owner_exists",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("t0-metadata-shape");
    let options = capped(Freedom::WriteInRepo, 2);
    // Metadata that states another stdin shape than the declaration binds.
    let disagree = Tamper {
        metadata_shape: Some(StdinShape::PipeOnce),
        ..Tamper::default()
    };
    let seed = build(&ctx, "read", &options, PROMPT, &disagree);
    assert!(prepare(&seed).is_err());
    // A prompt that is not the bytes the intent's digest binds.
    let ctx = Ctx::new("t0-prompt");
    let mut seed = build(&ctx, "read", &options, PROMPT, &Tamper::default());
    seed.intent.prompt.push('!');
    assert!(prepare(&seed).is_err());
    assert_eq!(ctx.fake.starts(), 0);
}
