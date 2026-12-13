#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Launch option tokens, the turn cap bound, the plan helpers and the exact refusal texts
//! (HarflowMCP 3ce4b9d server.py:315-411, backends/base.py:1012-1092).
use hf_domain::launch_options::{
    CapabilityRefusal, Freedom, LaunchOptions, LaunchPlan, RawLaunchOptions, ReasoningEffort,
    StdinPlan, StdinShape, TurnCap,
};

#[test]
fn freedom_tokens_round_trip_and_default_is_write_in_repo() {
    let tokens = ["read_only", "write_in_repo", "publish", "unrestricted"];
    let listed: Vec<&str> = Freedom::ALL.iter().map(|f| f.as_str()).collect();
    assert_eq!(listed, tokens);
    for (freedom, token) in Freedom::ALL.into_iter().zip(tokens) {
        assert_eq!(Freedom::parse(token), Some(freedom));
    }
    assert_eq!(Freedom::DEFAULT, Freedom::WriteInRepo);
}

#[test]
fn freedom_and_effort_parse_exactly_and_case_sensitively() {
    for bad in [
        "",
        " publish",
        "publish ",
        "Publish",
        "READ_ONLY",
        "write-in-repo",
    ] {
        assert_eq!(Freedom::parse(bad), None, "{bad:?}");
    }
    let tokens = ["low", "medium", "high", "xhigh"];
    for (effort, token) in ReasoningEffort::ALL.into_iter().zip(tokens) {
        assert_eq!(effort.as_str(), token);
        assert_eq!(ReasoningEffort::parse(token), Some(effort));
    }
    for bad in ["", "max", "Low", "XHIGH", "low "] {
        assert_eq!(ReasoningEffort::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn turn_cap_accepts_one_through_i64_max_only() {
    assert!(TurnCap::new(1).is_some());
    assert_eq!(
        TurnCap::new(i128::from(i64::MAX)).map(TurnCap::get),
        Some(i64::MAX as u64)
    );
    for refused in [
        0,
        -1,
        i128::from(i64::MIN),
        i128::from(i64::MAX) + 1,
        i128::from(u64::MAX),
        i128::MAX,
        i128::MIN,
    ] {
        assert_eq!(TurnCap::new(refused), None, "{refused}");
    }
    let cap = TurnCap::new(32).unwrap();
    assert_eq!((cap.get(), cap.as_decimal()), (32, "32".to_owned()));
}

#[test]
fn legacy_options_are_unrestricted_and_any_difference_leaves_legacy() {
    let legacy = LaunchOptions::legacy();
    assert_eq!(legacy.freedom, Freedom::Unrestricted);
    assert!(legacy.is_legacy());
    let others = [
        LaunchOptions {
            freedom: Freedom::Publish,
            ..legacy.clone()
        },
        LaunchOptions {
            max_turns: TurnCap::new(1),
            ..legacy.clone()
        },
        LaunchOptions {
            model: Some(String::new()),
            ..legacy.clone()
        },
        LaunchOptions {
            reasoning_effort: Some(ReasoningEffort::Low),
            ..legacy.clone()
        },
        LaunchOptions {
            network: Some(false),
            ..legacy.clone()
        },
    ];
    for other in others {
        assert!(!other.is_legacy(), "{other:?}");
    }
    assert_eq!(RawLaunchOptions::default().freedom, None);
}

#[test]
fn stdin_shape_tokens_parse_and_only_live_is_live() {
    for (shape, token) in [
        (StdinShape::Live, "live"),
        (StdinShape::Positional, "positional"),
        (StdinShape::PipeOnce, "pipe_once"),
    ] {
        assert_eq!(shape.token(), token);
        assert_eq!(StdinShape::parse(token), Some(shape));
        assert_eq!(shape.is_live(), shape == StdinShape::Live);
    }
    for bad in ["", "Live", "pipe-once", "pipeonce", "null"] {
        assert_eq!(StdinShape::parse(bad), None, "{bad:?}");
    }
}

fn plan(stdin: StdinPlan, args: &[&str], prompt_arg: Option<usize>) -> LaunchPlan {
    LaunchPlan {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        stdin,
        env: Vec::new(),
        prompt_arg,
    }
}

#[test]
fn plan_shape_follows_stdin_and_template_drops_only_the_prompt_token() {
    let live = plan(
        StdinPlan::Live(b"x\n".to_vec()),
        &["-p", "--model", "m"],
        None,
    );
    let piped = plan(
        StdinPlan::PipeOnce(b"long".to_vec()),
        &["-p", "--input-format", "text"],
        None,
    );
    let positional = plan(
        StdinPlan::Null,
        &["-p", "--session-id", "s", "--", "the prompt"],
        Some(4),
    );
    assert_eq!(live.shape(), StdinShape::Live);
    assert_eq!(piped.shape(), StdinShape::PipeOnce);
    assert_eq!(positional.shape(), StdinShape::Positional);
    assert_eq!(live.template(), Some(live.args.as_slice()));
    assert_eq!(piped.template(), Some(piped.args.as_slice()));
    assert_eq!(
        positional.template(),
        Some(
            ["-p", "--session-id", "s", "--"]
                .map(String::from)
                .as_slice()
        )
    );
}

#[test]
fn the_template_follows_the_prompt_index_not_the_stdin_shape() {
    // A backend may put the prompt in argv and still pipe other input, or have no prompt token.
    let piped_with_prompt = plan(
        StdinPlan::PipeOnce(b"x".to_vec()),
        &["a", "b", "prompt"],
        Some(2),
    );
    let ab = ["a", "b"].map(String::from);
    assert_eq!(piped_with_prompt.template(), Some(ab.as_slice()));
    let null_without_prompt = plan(StdinPlan::Null, &["a", "b"], None);
    assert_eq!(null_without_prompt.template(), Some(ab.as_slice()));
    let none: [String; 0] = [];
    assert_eq!(
        plan(StdinPlan::Null, &["only"], Some(0)).template(),
        Some(none.as_slice())
    );
    assert_eq!(
        plan(StdinPlan::Null, &[], None).template(),
        Some(none.as_slice())
    );
}

#[test]
fn a_prompt_index_that_is_not_the_last_argument_has_no_template() {
    assert_eq!(
        plan(StdinPlan::Null, &["a", "p", "c"], Some(1)).template(),
        None
    );
    assert_eq!(plan(StdinPlan::Null, &["a"], Some(9)).template(), None);
    assert_eq!(plan(StdinPlan::Null, &[], Some(0)).template(), None);
    // The last-index test cannot overflow.
    assert_eq!(
        plan(StdinPlan::Null, &["a"], Some(usize::MAX)).template(),
        None
    );
}

fn message(refusal: CapabilityRefusal) -> String {
    refusal.message()
}

#[test]
fn request_refusal_texts_are_exact() {
    assert_eq!(
        message(CapabilityRefusal::EmptyPrompt),
        "prompt must be a non-empty string"
    );
    assert_eq!(
        message(CapabilityRefusal::UnknownFreedom("bogus".into())),
        "unknown freedom 'bogus'; expected one of ['read_only', 'write_in_repo', 'publish', 'unrestricted']"
    );
    assert_eq!(
        message(CapabilityRefusal::TurnCapBelowOne(
            "-170141183460469231731687303715884105729".into()
        )),
        "max_turns must be >= 1, got -170141183460469231731687303715884105729"
    );
    assert_eq!(
        message(CapabilityRefusal::TurnCapTooLarge(
            "9223372036854775808".into()
        )),
        "max_turns must be at most 9223372036854775807, got 9223372036854775808"
    );
    assert_eq!(
        message(CapabilityRefusal::TurnCapUnsupported {
            backend: "stub",
            max_turns: "5".into()
        }),
        "the stub CLI has no turn cap, so max_turns=5 cannot be honoured; omit it, or use a backend whose capabilities report supports_turn_cap"
    );
}

#[test]
fn py_repr_quoting_in_refusal_texts_follows_python() {
    let unknown = |text: &str| message(CapabilityRefusal::UnknownFreedom(text.into()));
    let tail = "; expected one of ['read_only', 'write_in_repo', 'publish', 'unrestricted']";
    // A single quote alone switches the delimiter; both kinds keep the single quote and escape it.
    assert_eq!(unknown("it's"), format!("unknown freedom \"it's\"{tail}"));
    assert_eq!(
        unknown("say \"hi\""),
        format!("unknown freedom 'say \"hi\"'{tail}")
    );
    assert_eq!(
        unknown("a'b\"c"),
        format!("unknown freedom 'a\\'b\"c'{tail}")
    );
    // Printable non-ASCII stays literal; non-printable code points are escaped.
    assert_eq!(
        unknown("caf\u{e9} \u{65e5}\u{672c}"),
        format!("unknown freedom 'caf\u{e9} \u{65e5}\u{672c}'{tail}")
    );
    assert_eq!(
        unknown("\u{1f600}"),
        format!("unknown freedom '\u{1f600}'{tail}")
    );
    assert_eq!(
        unknown("a\u{a0}b"),
        format!("unknown freedom 'a\\xa0b'{tail}")
    );
    assert_eq!(
        unknown("\u{2028}\u{200b}"),
        format!("unknown freedom '\\u2028\\u200b'{tail}")
    );
    assert_eq!(
        unknown("\u{e000}\u{f0000}"),
        format!("unknown freedom '\\ue000\\U000f0000'{tail}")
    );
    assert_eq!(
        unknown("\n\t\\\u{0}\u{7f}"),
        format!("unknown freedom '\\n\\t\\\\\\x00\\x7f'{tail}")
    );
    assert_eq!(unknown(""), format!("unknown freedom ''{tail}"));
}

#[test]
fn effort_refusal_texts_are_exact() {
    assert_eq!(
        message(CapabilityRefusal::UnknownEffort("max".into())),
        "unknown reasoning_effort 'max'; expected one of ['low', 'medium', 'high', 'xhigh']"
    );
    assert_eq!(
        message(CapabilityRefusal::EffortUnsupported {
            backend: "stub",
            effort: "low".into()
        }),
        "the stub CLI has no reasoning effort control, so reasoning_effort='low' cannot be honoured; omit it, or use a backend whose capabilities report reasoning_effort.accepts_parameter"
    );
    assert_eq!(
        message(CapabilityRefusal::EffortLevel {
            backend: "stub",
            effort: "xhigh".into(),
            levels: &[ReasoningEffort::Low, ReasoningEffort::High],
        }),
        "the stub CLI does not accept reasoning_effort='xhigh'; it accepts ['low', 'high']"
    );
    assert_eq!(
        message(CapabilityRefusal::EffortLevel {
            backend: "stub",
            effort: "low".into(),
            levels: &[]
        }),
        "the stub CLI does not accept reasoning_effort='low'; it accepts []"
    );
}

#[test]
fn model_and_network_refusal_texts_are_exact() {
    assert_eq!(
        message(CapabilityRefusal::ModelUnsupported {
            backend: "stub",
            model: "o'brien".into()
        }),
        "the stub CLI has no model selection flag, so model=\"o'brien\" cannot be honoured; omit it, or use a backend whose capabilities report supports_model_selection"
    );
    assert_eq!(
        message(CapabilityRefusal::ModelInvalid),
        "model must be at most 2048 bytes, contain no control character and not start with '-'"
    );
    assert_eq!(
        message(CapabilityRefusal::NetworkEnable {
            backend: "stub",
            freedom: Freedom::Publish,
            allowed: &[Freedom::ReadOnly, Freedom::WriteInRepo],
        }),
        "the stub backend cannot enable network at freedom 'publish'; network=True is accepted only at ['read_only', 'write_in_repo'] \u{2014} see its network_control caveats for why"
    );
    assert_eq!(
        message(CapabilityRefusal::NetworkNoBarrier { backend: "claude" }),
        "the claude backend has no network barrier of its own to raise, so network=False cannot be honoured; omit it, or use a backend whose capabilities report network_control.can_block"
    );
    assert_eq!(
        message(CapabilityRefusal::NetworkBlock {
            backend: "stub",
            freedom: Freedom::Unrestricted,
            allowed: &[Freedom::ReadOnly],
        }),
        "the stub backend cannot block network at freedom 'unrestricted'; network=False is accepted only at ['read_only']"
    );
}
