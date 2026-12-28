#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Strict decoding of the declared launch configuration: each single break is refused.
use hf_application::task_runtime::InvalidIntent;
use hf_domain::{
    launch_options::{ClaudePromptPolicy, Freedom, LaunchOptions, StdinShape, TurnCap},
    task_runtime::BackgroundRequirement::{self, Required},
};
use hf_interfaces::task_runtime::{
    DeclaredLaunch, declaration_configuration, declared_configuration,
    decode_declared_configuration,
};

fn declared(
    freedom: Freedom,
    shape: StdinShape,
    requirement: BackgroundRequirement,
) -> DeclaredLaunch {
    let capped = !shape.is_live();
    DeclaredLaunch {
        requirement,
        launch: LaunchOptions {
            freedom,
            max_turns: capped.then(|| TurnCap::new(3).unwrap()),
            model: None,
            reasoning_effort: None,
            network: None,
        },
        shape,
        backend: hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
    }
}
fn text(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u32).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
}

#[test]
fn unknown_or_duplicate_prompt_policy_extensions_are_refused() {
    let good = declared_configuration(&declared(
        Freedom::WriteInRepo,
        StdinShape::PipeOnce,
        Required,
    ))
    .unwrap();
    for token in ["claude-prompt-linux-stdin-v2", "unknown-v1"] {
        let mut malformed = good.clone();
        text(&mut malformed, token);
        assert_eq!(
            decode_declared_configuration(&malformed),
            Err(InvalidIntent)
        );
    }
    let mut duplicate = declared_configuration(&declared(
        Freedom::WriteInRepo,
        StdinShape::PipeOnce,
        Required,
    ))
    .unwrap();
    text(&mut duplicate, "claude-prompt-linux-stdin-v1");
    text(&mut duplicate, "claude-prompt-linux-stdin-v1");
    assert_eq!(
        decode_declared_configuration(&duplicate),
        Err(InvalidIntent)
    );
}
/// A v2 configuration assembled field by field, so a test can break exactly one of them.
/// One edit of the good fields.
type Break = fn(&mut Fields);
struct Fields {
    freedom: &'static str,
    shape: &'static str,
    cap: &'static str,
    presence: u8,
    model: &'static str,
    effort: &'static str,
    network: &'static str,
    requirement: &'static str,
}
impl Fields {
    const GOOD: Fields = Fields {
        freedom: "publish",
        shape: "positional",
        cap: "3",
        presence: 1,
        model: "sonnet",
        effort: "high",
        network: "true",
        requirement: "required",
    };
    fn bytes(&self) -> Vec<u8> {
        let mut out = b"public-task-v2/claude/background-declaration-v1/".to_vec();
        text(&mut out, self.freedom);
        text(&mut out, self.shape);
        text(&mut out, self.cap);
        out.push(self.presence);
        text(&mut out, self.model);
        text(&mut out, self.effort);
        text(&mut out, self.network);
        text(&mut out, self.requirement);
        out
    }
}

#[test]
fn the_good_field_builder_decodes_and_each_single_break_is_refused() {
    let good = Fields::GOOD.bytes();
    assert_eq!(
        declared_configuration(&decode_declared_configuration(&good).unwrap()).unwrap(),
        good
    );
    let breaks: [(&str, Break); 18] = [
        ("freedom case", |f| f.freedom = "Publish"),
        ("freedom empty", |f| f.freedom = ""),
        ("shape token", |f| f.shape = "pipe-once"),
        ("cap with live", |f| f.shape = "live"),
        ("no cap when capped", |f| f.cap = ""),
        ("cap zero", |f| f.cap = "0"),
        ("cap leading zero", |f| f.cap = "03"),
        ("cap plus sign", |f| f.cap = "+3"),
        ("cap negative", |f| f.cap = "-3"),
        ("cap above i64", |f| f.cap = "9223372036854775808"),
        ("cap not digits", |f| f.cap = "3 "),
        ("presence two", |f| f.presence = 2),
        ("absent model with text", |f| f.presence = 0),
        ("effort max", |f| f.effort = "max"),
        ("network yes", |f| f.network = "yes"),
        ("network capital", |f| f.network = "True"),
        ("requirement", |f| f.requirement = "incidental"),
        ("requirement idle", |f| f.requirement = "incidental/1"),
    ];
    for (name, apply) in breaks {
        let mut fields = Fields::GOOD;
        apply(&mut fields);
        assert_eq!(
            decode_declared_configuration(&fields.bytes()),
            Err(InvalidIntent),
            "{name}"
        );
    }
}

#[test]
fn structural_damage_to_the_bytes_is_refused() {
    let good = Fields::GOOD.bytes();
    let mut trailing = good.clone();
    trailing.push(0);
    let mut short = good.clone();
    short.pop();
    let mut prefix = good.clone();
    prefix[0] = b'P';
    let mut lying = good.clone();
    let at = b"public-task-v2/claude/background-declaration-v1/".len();
    lying[at + 3] = 99;
    for (name, bytes) in [
        ("trailing", trailing),
        ("short", short),
        ("prefix", prefix),
        ("lying length", lying),
        ("empty", Vec::new()),
        (
            "prefix only",
            b"public-task-v2/claude/background-declaration-v1/".to_vec(),
        ),
        (
            "legacy plus tail",
            [declaration_configuration(Required), vec![b'x']].concat(),
        ),
        (
            "legacy uppercase",
            declaration_configuration(Required).to_ascii_uppercase(),
        ),
    ] {
        assert_eq!(
            decode_declared_configuration(&bytes),
            Err(InvalidIntent),
            "{name}"
        );
    }
    let mut with_nul = Fields::GOOD;
    with_nul.model = "a\0b";
    assert_eq!(
        decode_declared_configuration(&with_nul.bytes()),
        Err(InvalidIntent)
    );
}

#[test]
fn encoding_refuses_a_cap_that_disagrees_with_the_shape_and_oversized_text() {
    let mut live_with_cap = declared(Freedom::Publish, StdinShape::Live, Required);
    live_with_cap.launch.max_turns = TurnCap::new(2);
    assert_eq!(declared_configuration(&live_with_cap), Err(InvalidIntent));
    let mut capped_without = declared(Freedom::Publish, StdinShape::Positional, Required);
    capped_without.launch.max_turns = None;
    assert_eq!(declared_configuration(&capped_without), Err(InvalidIntent));
    let mut long = declared(Freedom::Publish, StdinShape::Live, Required);
    long.launch.model = Some("m".repeat(4097));
    assert_eq!(declared_configuration(&long), Err(InvalidIntent));
    long.launch.model = Some("m".repeat(4096));
    assert!(declared_configuration(&long).is_ok());
}
