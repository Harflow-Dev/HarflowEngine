//! Seeds a declared launch of any shape: the production plan, enforcement and bindings, with
//! optional tampering of one binding so the owner's own re-derivation can be shown to refuse it.
use super::{ctx::Ctx, harness::deadline, probe::Seed};
use crate::task_runtime::{HeldRoot, binding::LiveCodec, invocation_digest_for};
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest},
    owner_runtime::DigestPort,
};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::{
    backend_capabilities::Enforcement,
    launch_options::{ClaudePromptPolicy, LaunchOptions, StdinShape},
    ownership::Digest,
    task_runtime::BackgroundRequirement,
};
use hf_interfaces::task_runtime::{
    DeclaredLaunch, LaunchMetadata, configuration_digest, decode_metadata, encode_declared_launch,
    encode_environment, encode_metadata,
};
use hf_storage::Sha256Digest;

pub(super) const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;

/// One binding to break; every other binding is the honest value.
#[derive(Default)]
pub(super) struct Tamper {
    /// The shape the declaration states (the plan's own shape otherwise).
    pub(super) declared_shape: Option<StdinShape>,
    /// The options the invocation digest is computed from.
    pub(super) digest_options: Option<LaunchOptions>,
    /// An edit of the enforcement the stored metadata discloses.
    pub(super) enforcement: Option<fn(&mut Enforcement)>,
    /// Bind the first checkpoint's fixed-argv invocation digest instead.
    pub(super) legacy_digest: bool,
    /// The shape the stored metadata states (the declaration's otherwise).
    pub(super) metadata_shape: Option<StdinShape>,
}

fn sha(bytes: &[u8]) -> Digest {
    Sha256Digest.digest_parts(&[bytes])
}

/// A declared launch seeded up to, but not including, T0. `log` is the argv log the fake agent
/// writes (its sibling `.stdin` file holds the raw stdin bytes).
pub(super) fn build(
    ctx: &Ctx,
    steps: &str,
    launch: &LaunchOptions,
    prompt: &str,
    tamper: &Tamper,
) -> Seed {
    build_with_policy(
        ctx,
        steps,
        launch,
        prompt,
        tamper,
        ClaudePromptPolicy::RecordedMac,
    )
}

pub(super) fn build_with_policy(
    ctx: &Ctx,
    steps: &str,
    launch: &LaunchOptions,
    prompt: &str,
    tamper: &Tamper,
    prompt_policy: ClaudePromptPolicy,
) -> Seed {
    let mut seed = ctx.seed_unprepared(steps, VERSION, prompt);
    let cwd = seed.invitation.cwd.clone();
    let codec = LiveCodec;
    let planner = ClaudeLaunch::with_policy(&codec, prompt_policy);
    let request = LaunchRequest {
        session: seed.invitation.session.as_ref(),
        prompt,
        cwd: &cwd,
        options: launch,
    };
    let plan = planner.plan(&request).expect("plan");
    let shape = plan.shape();
    let declared = DeclaredLaunch {
        requirement: BackgroundRequirement::Required,
        launch: launch.clone(),
        shape: tamper.declared_shape.unwrap_or(shape),
        backend: hf_domain::launch_options::LaunchBackend::Claude(prompt_policy),
    };
    let mut enforcement = planner.enforcement(&cwd, launch).expect("enforcement");
    if let Some(edit) = tamper.enforcement {
        edit(&mut enforcement);
    }
    let configuration = configuration_digest(&Sha256Digest, &declared).unwrap();
    let mut metadata = decode_metadata(&seed.intent.metadata).unwrap();
    metadata.model = launch.model.clone();
    metadata.configuration_reference = configuration.as_str().to_owned();
    metadata.launch = (!declared.is_legacy()).then(|| LaunchMetadata {
        options: launch.clone(),
        shape: tamper.metadata_shape.unwrap_or(declared.shape),
        enforcement,
        backend: declared.backend,
    });
    seed.intent.metadata = encode_metadata(&metadata).unwrap();
    seed.intent.metadata_digest = sha(&seed.intent.metadata);
    // The agent records what it was started with.
    seed.env.push((
        "FAKE_ARGV_LOG".into(),
        ctx.dir.join("argv.json").to_str().unwrap().into(),
    ));
    seed.env.sort();
    let session = seed.invitation.session.clone().unwrap();
    let invocation = if tamper.legacy_digest {
        crate::task_runtime::invocation_digest(&session)
    } else {
        let options = tamper.digest_options.as_ref().unwrap_or(launch);
        let template = if tamper.digest_options.is_some() {
            let other = LaunchRequest { options, ..request };
            planner
                .plan(&other)
                .expect("plan")
                .template()
                .expect("template")
                .to_vec()
        } else {
            plan.template().expect("template").to_vec()
        };
        invocation_digest_for(options, declared.shape, &template)
    };
    let environment_digest = sha(&encode_environment(&seed.env).unwrap());
    let invitation = &mut seed.invitation;
    invitation.environment_digest = environment_digest;
    invitation.metadata_digest = seed.intent.metadata_digest.clone();
    invitation.configuration_digest = configuration;
    invitation.invocation_digest = invocation;
    let payload = encode_declared_launch(&Sha256Digest, invitation, &declared).unwrap();
    seed.preparation.digest = sha(&payload);
    seed.preparation.payload = payload;
    seed
}

/// The agent's argv/stdin record of the run, as the fake writes it.
pub(super) struct Record {
    pub(super) argv: Vec<String>,
    pub(super) stdin_kind: String,
    pub(super) stdin: Vec<u8>,
}
pub(super) fn record(ctx: &Ctx) -> Record {
    let text = std::fs::read_to_string(ctx.dir.join("argv.json")).expect("argv log");
    Record {
        argv: json_strings(&text, "argv"),
        stdin_kind: json_strings(&text, "stdin_kind").remove(0),
        stdin: std::fs::read(ctx.dir.join("argv.json.stdin")).unwrap_or_default(),
    }
}

/// The strings of `"key": "x"` or `"key": ["x", "y"]` in the flat JSON the fake writes (no
/// JSON crate here). Understands the escapes Python's `json.dump` writes.
fn json_strings(text: &str, key: &str) -> Vec<String> {
    let at = text.find(&format!("\"{key}\":")).expect("key") + key.len() + 3;
    let rest = text[at..].trim_start();
    let (list, mut chars) = match rest.strip_prefix('[') {
        Some(inner) => (true, inner.chars().peekable()),
        None => (false, rest.chars().peekable()),
    };
    let mut out = Vec::new();
    loop {
        match chars.next() {
            Some('"') => {
                let mut value = String::new();
                loop {
                    match chars.next().expect("closing quote") {
                        '"' => break,
                        '\\' => match chars.next().expect("escape") {
                            'n' => value.push('\n'),
                            't' => value.push('\t'),
                            'r' => value.push('\r'),
                            'b' => value.push('\u{8}'),
                            'f' => value.push('\u{c}'),
                            'u' => {
                                let hex: String = chars.by_ref().take(4).collect();
                                value.push(
                                    char::from_u32(u32::from_str_radix(&hex, 16).unwrap())
                                        .expect("scalar value"),
                                );
                            }
                            other => value.push(other),
                        },
                        c => value.push(c),
                    }
                }
                out.push(value);
                if !list {
                    return out;
                }
            }
            Some(']') | None => return out,
            Some(_) => {}
        }
    }
}

/// T0, as the dispatcher's prepare does it.
pub(super) fn prepare(seed: &Seed) -> Result<(), crate::task_runtime::Error> {
    let hold = HeldRoot::open(&seed.root, &seed.invitation, deadline())?;
    let at = deadline();
    crate::task_runtime::prepare(&hold, &seed.preparation, &seed.intent, at, at).map(|_| ())
}
