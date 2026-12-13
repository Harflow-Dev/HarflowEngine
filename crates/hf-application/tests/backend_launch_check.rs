#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The neutral launch option check: refusal order (freedom, cap, effort, model, network), the
//! default freedom and Python integer rendering, against a Claude-like record and a stub record.
use hf_application::backend_launch::{check_launch_options, network};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl},
    launch_options::{
        CapabilityRefusal, Freedom, LaunchOptions, RawLaunchOptions, ReasoningEffort, TurnCap,
    },
    py_int,
};

const NO_CAVEATS: &[&str] = &[];

const fn record(
    name: &'static str,
    cap: bool,
    model: bool,
    effort: EffortCapability,
    network: NetworkControl,
) -> BackendCapabilities {
    BackendCapabilities {
        name,
        binary: name,
        tracks_background_tasks: false,
        supports_auto_continue: false,
        chooses_session_id: true,
        supports_turn_cap: cap,
        reports_cost_usd: false,
        os_sandbox: false,
        per_command_deny: false,
        supports_model_selection: model,
        reasoning_effort: effort,
        network_control: network,
        supports_live_input: false,
        system_guidance: None,
        supports_caller_approvals: false,
        live_input_message_is_turn: false,
        resume_may_start_fresh: false,
    }
}
const fn effort(accepts: bool, levels: &'static [ReasoningEffort]) -> EffortCapability {
    EffortCapability {
        accepts_parameter: accepts,
        levels,
        native_flag: "--effort",
        accepted_in_real_run: accepts,
        levels_change_behaviour: false,
        caveats: NO_CAVEATS,
    }
}

/// The shape of the Claude record: cap, model, every effort, enable anywhere, never block.
static CLAUDE_LIKE: BackendCapabilities = record(
    "claude",
    true,
    true,
    effort(true, &ReasoningEffort::ALL),
    NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &[],
        caveats: NO_CAVEATS,
    },
);
/// No cap, no model flag, two effort levels, network only at read_only (enable and block).
static STUB: BackendCapabilities = record(
    "stub",
    false,
    false,
    effort(true, &[ReasoningEffort::Low, ReasoningEffort::Medium]),
    NetworkControl {
        can_enable: &[Freedom::ReadOnly],
        can_block: &[Freedom::ReadOnly],
        caveats: NO_CAVEATS,
    },
);
/// No effort control at all.
static NO_EFFORT: BackendCapabilities = record(
    "plain",
    true,
    true,
    effort(false, &[]),
    NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &Freedom::ALL,
        caveats: NO_CAVEATS,
    },
);

fn int(text: &str) -> Option<py_int::PyInt> {
    Some(py_int::parse(text).unwrap())
}
fn refusal(caps: &BackendCapabilities, raw: &RawLaunchOptions) -> CapabilityRefusal {
    check_launch_options(caps, raw).unwrap_err()
}
fn ok(caps: &BackendCapabilities, raw: &RawLaunchOptions) -> LaunchOptions {
    check_launch_options(caps, raw).unwrap()
}

#[test]
fn nothing_requested_yields_the_default_freedom_and_no_options() {
    for caps in [&CLAUDE_LIKE, &STUB, &NO_EFFORT] {
        let options = ok(caps, &RawLaunchOptions::default());
        assert_eq!(
            options,
            LaunchOptions {
                freedom: Freedom::WriteInRepo,
                max_turns: None,
                model: None,
                reasoning_effort: None,
                network: None,
            }
        );
    }
}

#[test]
fn an_empty_freedom_text_means_the_default_but_other_blanks_are_unknown() {
    let with = |text: &str| RawLaunchOptions {
        freedom: Some(text.into()),
        ..Default::default()
    };
    assert_eq!(ok(&CLAUDE_LIKE, &with("")).freedom, Freedom::WriteInRepo);
    for text in [" ", "Publish", "publish ", "write-in-repo"] {
        assert_eq!(
            refusal(&CLAUDE_LIKE, &with(text)),
            CapabilityRefusal::UnknownFreedom(text.into())
        );
    }
    for freedom in Freedom::ALL {
        assert_eq!(ok(&CLAUDE_LIKE, &with(freedom.as_str())).freedom, freedom);
    }
}

#[test]
fn accepted_values_are_carried_through_including_an_empty_model() {
    let raw = RawLaunchOptions {
        freedom: Some("publish".into()),
        max_turns: int("9223372036854775807"),
        model: Some(String::new()),
        reasoning_effort: Some("xhigh".into()),
        network: Some(true),
    };
    let options = ok(&CLAUDE_LIKE, &raw);
    assert_eq!(options.freedom, Freedom::Publish);
    assert_eq!(options.max_turns, TurnCap::new(i128::from(i64::MAX)));
    assert_eq!(options.model.as_deref(), Some(""));
    assert_eq!(options.reasoning_effort, Some(ReasoningEffort::Xhigh));
    assert_eq!(options.network, Some(true));
}

/// Every option is wrong on the stub; fixing the earliest one exposes the next in order.
#[test]
fn refusals_come_in_the_order_freedom_cap_effort_model_network() {
    let mut raw = RawLaunchOptions {
        freedom: Some("bogus".into()),
        max_turns: int("0"),
        model: Some("m".into()),
        reasoning_effort: Some("bogus".into()),
        network: Some(true),
    };
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::UnknownFreedom("bogus".into())
    );
    raw.freedom = Some("publish".into());
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::TurnCapBelowOne("0".into())
    );
    raw.max_turns = int("4");
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::TurnCapUnsupported {
            backend: "stub",
            max_turns: "4".into()
        }
    );
    raw.max_turns = None;
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::UnknownEffort("bogus".into())
    );
    raw.reasoning_effort = Some("xhigh".into());
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::EffortLevel {
            backend: "stub",
            effort: "xhigh".into(),
            levels: &[ReasoningEffort::Low, ReasoningEffort::Medium],
        }
    );
    raw.reasoning_effort = Some("low".into());
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::ModelUnsupported {
            backend: "stub",
            model: "m".into()
        }
    );
    raw.model = None;
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::NetworkEnable {
            backend: "stub",
            freedom: Freedom::Publish,
            allowed: &[Freedom::ReadOnly],
        }
    );
    raw.freedom = Some("read_only".into());
    assert_eq!(ok(&STUB, &raw).network, Some(true));
}

#[test]
fn an_empty_model_still_needs_a_model_flag() {
    let raw = RawLaunchOptions {
        model: Some(String::new()),
        ..Default::default()
    };
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::ModelUnsupported {
            backend: "stub",
            model: String::new()
        }
    );
}

#[test]
fn effort_without_any_control_is_refused_after_the_level_is_known() {
    let raw = |level: &str| RawLaunchOptions {
        reasoning_effort: Some(level.into()),
        ..Default::default()
    };
    assert_eq!(
        refusal(&NO_EFFORT, &raw("low")),
        CapabilityRefusal::EffortUnsupported {
            backend: "plain",
            effort: "low".into()
        }
    );
    assert_eq!(
        refusal(&NO_EFFORT, &raw("max")),
        CapabilityRefusal::UnknownEffort("max".into())
    );
}

#[test]
fn network_false_is_refused_without_a_barrier_and_outside_the_blockable_freedoms() {
    let raw = |freedom: Option<&str>, value| RawLaunchOptions {
        freedom: freedom.map(Into::into),
        network: value,
        ..Default::default()
    };
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw(Some("read_only"), Some(false))),
        CapabilityRefusal::NetworkNoBarrier { backend: "claude" }
    );
    // The default freedom (write_in_repo) is the one checked when none is given.
    assert_eq!(
        refusal(&STUB, &raw(None, Some(false))),
        CapabilityRefusal::NetworkBlock {
            backend: "stub",
            freedom: Freedom::WriteInRepo,
            allowed: &[Freedom::ReadOnly],
        }
    );
    assert_eq!(
        refusal(&STUB, &raw(Some(""), Some(true))),
        CapabilityRefusal::NetworkEnable {
            backend: "stub",
            freedom: Freedom::WriteInRepo,
            allowed: &[Freedom::ReadOnly],
        }
    );
    assert_eq!(
        ok(&STUB, &raw(Some("read_only"), Some(false))).network,
        Some(false)
    );
    for freedom in Freedom::ALL {
        assert_eq!(network(&STUB, freedom, None), Ok(()));
    }
    assert_eq!(
        network(&CLAUDE_LIKE, Freedom::Unrestricted, Some(true)),
        Ok(())
    );
}

#[test]
fn turn_caps_below_one_render_python_decimals_for_any_size() {
    let cap = |text: &str| RawLaunchOptions {
        max_turns: int(text),
        ..Default::default()
    };
    let huge_negative = format!("-{}", "9".repeat(60));
    for (input, rendered) in [
        ("0", "0"),
        ("-0", "0"),
        ("+0", "0"),
        ("-1", "-1"),
        ("-9223372036854775808", "-9223372036854775808"),
        (
            "-170141183460469231731687303715884105728",
            "-170141183460469231731687303715884105728",
        ),
        (
            "-170141183460469231731687303715884105729",
            "-170141183460469231731687303715884105729",
        ),
        (huge_negative.as_str(), huge_negative.as_str()),
        ("-0_0_7", "-7"),
    ] {
        assert_eq!(
            refusal(&CLAUDE_LIKE, &cap(input)),
            CapabilityRefusal::TurnCapBelowOne(rendered.into()),
            "{input}"
        );
    }
}

#[test]
fn a_cap_below_one_wins_over_an_unsupported_cap_and_over_later_options() {
    let raw = RawLaunchOptions {
        max_turns: int("-3"),
        reasoning_effort: Some("bogus".into()),
        ..Default::default()
    };
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::TurnCapBelowOne("-3".into())
    );
}

#[test]
fn caps_above_i64_max_are_refused_only_after_every_python_check() {
    let big = "9223372036854775808";
    let huge = "170141183460469231731687303715884105728";
    let mut raw = RawLaunchOptions {
        max_turns: int(big),
        reasoning_effort: Some("bogus".into()),
        ..Default::default()
    };
    // Effort, model and network refusals all come first.
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw),
        CapabilityRefusal::UnknownEffort("bogus".into())
    );
    raw.reasoning_effort = None;
    raw.network = Some(false);
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw),
        CapabilityRefusal::NetworkNoBarrier { backend: "claude" }
    );
    raw.network = None;
    raw.freedom = Some("bogus".into());
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw),
        CapabilityRefusal::UnknownFreedom("bogus".into())
    );
    // A backend without a turn cap reports the Python text, not the Rust bound.
    raw.freedom = None;
    assert_eq!(
        refusal(&STUB, &raw),
        CapabilityRefusal::TurnCapUnsupported {
            backend: "stub",
            max_turns: big.into()
        }
    );
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw),
        CapabilityRefusal::TurnCapTooLarge(big.into())
    );
    raw.max_turns = int(huge);
    assert_eq!(
        refusal(&CLAUDE_LIKE, &raw),
        CapabilityRefusal::TurnCapTooLarge(huge.into())
    );
    raw.max_turns = int("9223372036854775807");
    assert!(check_launch_options(&CLAUDE_LIKE, &raw).is_ok());
}
