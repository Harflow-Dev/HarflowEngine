#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The 16384-byte bound on launch metadata and on the projections derived from it: the worst
//! fitting launch and one the preflight refuses before any child can exist.
#[path = "launch_support/mod.rs"]
mod support;

use hf_application::task_runtime::TerminalProjectionFacts;
use hf_application::task_runtime::{InitialIntentValidator, InvalidIntent};
use hf_domain::launch_options::{
    ClaudePromptPolicy, Freedom, LaunchOptions, ReasoningEffort, StdinShape, TurnCap,
};
use hf_domain::task_lifecycle::CancelIntent;
use hf_interfaces::task_runtime::{
    InitialLaunchMetadata, LaunchValidator, encode_metadata, spawn_projection_for,
    terminal_projection_with_intent,
};
use support::*;

const CAP: usize = 16_384;

/// Publish has the longest enforcement text; every optional member and the notice are present.
fn worst_options(model: &str) -> LaunchOptions {
    LaunchOptions {
        freedom: Freedom::Publish,
        max_turns: TurnCap::new(i128::from(i64::MAX)),
        model: Some(model.into()),
        reasoning_effort: Some(ReasoningEffort::Xhigh),
        network: Some(true),
    }
}
/// A launch whose escape-heavy title, model and repository path are chosen by the caller.
fn launch(
    title: &str,
    model: &str,
    repo: &str,
) -> (InitialLaunchMetadata, hf_domain::ownership::PreparedRequest) {
    let options = worst_options(model);
    let (request, v) = declared_request_at(&options, StdinShape::Positional, repo);
    let launch = hf_interfaces::task_runtime::LaunchMetadata {
        options,
        shape: StdinShape::Positional,
        backend: hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac),
        enforcement: enforcement(Freedom::Publish),
    };
    let mut meta = metadata_for(&v, Some(launch));
    meta.repo = repo.into();
    meta.title = Some(title.into());
    (meta, request)
}
fn preflight(title: &str, model: &str, repo: &str) -> Result<(), InvalidIntent> {
    let (meta, request) = launch(title, model, repo);
    let v = hf_interfaces::task_runtime::decode_production_invitation_with(
        &FakeDigest,
        &request.payload,
    )?
    .invitation;
    let intent = hf_domain::task_runtime::LaunchIntentCreate {
        task: task_id(),
        metadata: encode_metadata(&meta)?,
        metadata_digest: v.metadata_digest.clone(),
        prompt: "p".into(),
        prompt_digest: v.prompt_digest.clone(),
    };
    InitialIntentValidator::validate(
        &LaunchValidator {
            digest: &FakeDigest,
        },
        &request,
        &intent,
    )
}
/// Control characters JSON-escape to six bytes each, the heaviest per-byte expansion.
fn heavy(count: usize) -> String {
    "\u{1}".repeat(count)
}
fn long_repo() -> String {
    // Quotes escape to two bytes each; the path stays under the 4096-byte limit.
    format!("/{}", "\"".repeat(1500))
}

#[test]
fn the_worst_fitting_launch_stays_under_the_cap_and_one_more_escaped_character_is_refused() {
    let (model, repo) = (heavy(300), long_repo());
    // Acceptance is monotonic in the title length: binary search for the last title that fits.
    let (mut low, mut high) = (0_usize, 2048_usize);
    assert!(preflight(&heavy(low), &model, &repo).is_ok());
    while low + 1 < high {
        let middle = (low + high) / 2;
        if preflight(&heavy(middle), &model, &repo).is_ok() {
            low = middle;
        } else {
            high = middle;
        }
    }
    let fitting = low;
    assert!(fitting > 800, "{fitting}");
    assert!(
        fitting < 2048,
        "the title alone must be able to overflow the projection"
    );
    // The next character overflows a projection, not the metadata: it is refused at preflight.
    let (over, _) = launch(&heavy(fitting + 1), &model, &repo);
    assert!(encode_metadata(&over).unwrap().len() <= CAP);
    assert_eq!(
        preflight(&heavy(fitting + 1), &model, &repo),
        Err(InvalidIntent)
    );

    let (fits, _) = launch(&heavy(fitting), &model, &repo);
    let bytes = encode_metadata(&fits).unwrap();
    assert!(bytes.len() <= CAP, "{}", bytes.len());
    let task = task_id();
    let mut f = facts(&task, "running");
    f.title = fits.title.as_deref();
    f.model = fits.model.as_deref();
    f.repo_path = &fits.repo;
    let (header, status) = spawn_projection_for(&f, fits.launch.as_ref()).unwrap();
    assert!(header.len() <= CAP && status.len() <= CAP);
    // The binding projection is the cancelled terminal one, built as the preflight builds it.
    let cancelled = terminal_projection_with_intent(
        &TerminalProjectionFacts {
            initial: hf_application::task_lifecycle::InitialProjectionFacts {
                status: "cancelled",
                started_at: "9999-12-31T23:59:59.999999+00:00",
                ..f
            },
            exit_code: i64::MIN,
            finished_at: "9999-12-31T23:59:59.999999+00:00",
            output_drained: true,
            launch_metadata: Some(&bytes),
        },
        Some(&CancelIntent {
            sequence: 1,
            reason: "user_requested".into(),
            accepted_at: "9999-12-31T23:59:59.999999+00:00".into(),
        }),
        None,
    )
    .unwrap();
    assert!(cancelled.0.len() <= CAP, "{}", cancelled.0.len());
    // One more escaped character (six bytes) would not fit: the boundary is tight.
    assert!(cancelled.0.len() + 6 > CAP, "{}", cancelled.0.len());
}

#[test]
fn an_oversized_projection_is_refused_before_spawn_though_the_metadata_fits() {
    let (meta, _) = launch(&heavy(2048), "m", "/workspace/repo");
    let bytes = encode_metadata(&meta).unwrap();
    assert!(bytes.len() < CAP, "{}", bytes.len());
    assert_eq!(
        preflight(&heavy(2048), "m", "/workspace/repo"),
        Err(InvalidIntent)
    );
    let task = task_id();
    let mut f = facts(&task, "running");
    f.title = meta.title.as_deref();
    f.model = meta.model.as_deref();
    assert_eq!(
        spawn_projection_for(&f, meta.launch.as_ref()),
        Err(InvalidIntent)
    );
    // The same holds for an escape-heavy model.
    assert_eq!(
        preflight("t", &heavy(2048), "/workspace/repo"),
        Err(InvalidIntent)
    );
}

#[test]
fn metadata_over_the_cap_is_refused_at_encode() {
    let (meta, _) = launch(&heavy(2048), &heavy(2048), "/workspace/repo");
    assert_eq!(encode_metadata(&meta), Err(InvalidIntent));
    // A title or model beyond 2048 bytes is refused whatever its escapes cost.
    let (meta, _) = launch(&"a".repeat(2049), "m", "/workspace/repo");
    assert_eq!(encode_metadata(&meta), Err(InvalidIntent));
    let (meta, _) = launch("t", &"a".repeat(2049), "/workspace/repo");
    assert_eq!(encode_metadata(&meta), Err(InvalidIntent));
}

#[test]
fn an_ordinary_worst_option_launch_fits_comfortably() {
    assert_eq!(
        preflight("Initial task", "claude-opus", "/workspace/repo"),
        Ok(())
    );
    let long_text = "x".repeat(1500);
    assert_eq!(preflight(&long_text, &long_text, "/workspace/repo"), Ok(()));
}
