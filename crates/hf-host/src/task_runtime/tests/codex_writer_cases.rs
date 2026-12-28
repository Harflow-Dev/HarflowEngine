use super::{
    cancel_subprocess::require_case,
    codex_stream_cases::{MESSAGE, SESSION, STDERR_QUOTA, TERMINAL, quota, session},
    driver::Driver,
    harness::{Ctx, Seed, WriterConfig, deadline},
    serial_case,
};
use crate::task_runtime::HeldRoot;
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest},
    digest::DigestPort,
};
use hf_domain::{
    launch_options::{LaunchBackend, LaunchOptions},
    process::ProcessExit,
    task_lifecycle::CancelRequest,
    task_runtime::{BackgroundRequirement, CaptureLoss, WriterOperation, WriterOutcome},
};
use hf_interfaces::task_runtime::{
    DeclaredLaunch, LaunchMetadata, configuration_digest, decode_metadata, encode_declared_launch,
    encode_metadata,
};
use hf_storage::Sha256Digest;

fn seed(ctx: &Ctx) -> Seed {
    let seed = declaration_seed(ctx, "Test prompt.", Vec::new(), LaunchOptions::legacy());
    prepare(&seed);
    seed
}

pub(super) fn declaration_seed(
    ctx: &Ctx,
    prompt: &str,
    roots: Vec<String>,
    launch: LaunchOptions,
) -> Seed {
    let mut seed = ctx.seed_unprepared("read", hf_backends::backend_launch::CODEX_VERSION, prompt);
    let planner = hf_backends::codex::CodexLaunch::new(roots);
    let cwd = &seed.invitation.cwd;
    let plan = planner
        .plan(&LaunchRequest {
            session: None,
            prompt: &seed.intent.prompt,
            cwd,
            options: &launch,
        })
        .unwrap();
    let declared = DeclaredLaunch {
        requirement: BackgroundRequirement::Required,
        launch: launch.clone(),
        shape: plan.shape(),
        backend: LaunchBackend::Codex,
    };
    let configuration = configuration_digest(&Sha256Digest, &declared).unwrap();
    let mut metadata = decode_metadata(&seed.intent.metadata).unwrap();
    metadata.session = None;
    metadata.model = launch.model.clone();
    metadata.configuration_reference = configuration.as_str().into();
    metadata.launch = Some(LaunchMetadata {
        options: launch.clone(),
        shape: declared.shape,
        backend: declared.backend,
        enforcement: planner.enforcement(cwd, &launch).unwrap(),
    });
    seed.intent.metadata = encode_metadata(&metadata).unwrap();
    seed.intent.metadata_digest = Sha256Digest.digest_parts(&[&seed.intent.metadata]);
    seed.invitation.session = None;
    seed.invitation.expected_version = hf_backends::backend_launch::CODEX_VERSION.into();
    seed.invitation.configuration_digest = configuration;
    seed.invitation.metadata_digest = seed.intent.metadata_digest.clone();
    seed.invitation.invocation_digest = crate::task_runtime::invocation_digest_for(
        &launch,
        declared.shape,
        plan.template().unwrap(),
    );
    seed.preparation.payload =
        encode_declared_launch(&Sha256Digest, &seed.invitation, &declared).unwrap();
    seed.preparation.digest = Sha256Digest.digest_parts(&[&seed.preparation.payload]);
    seed
}

pub(super) fn prepare(seed: &Seed) {
    let hold = HeldRoot::open(&seed.root, &seed.invitation, deadline()).unwrap();
    let at = deadline();
    crate::task_runtime::prepare(&hold, &seed.preparation, &seed.intent, at, at).unwrap();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn session_publication_survives_omissions_and_cancel() {
    require_case(
        "task_runtime::tests::codex_writer_cases::session_publication_survives_omissions_and_cancel",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("codex-session");
    let seed = seed(&ctx);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    seed.store()
        .request_cancel(
            &CancelRequest {
                binding: seed.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-11-20T10:01:00Z".into(),
            },
            deadline(),
        )
        .unwrap();
    driver.command_with_outcome(WriterOperation::PollCancel, WriterOutcome::Adopted);
    let input = [MESSAGE.repeat(64), session(SESSION)].concat();
    let (first, rest) = input.as_bytes().split_at(12);
    driver.capture(first);
    assert!(seed.status_text().unwrap().contains("\"session_id\":null"));
    driver.capture(rest);
    assert_eq!(seed.evidence().observation.omitted_events, 1);
    let field = format!("\"session_id\":\"{SESSION}\"");
    assert!(seed.status_text().unwrap().contains(&field));
    driver.capture(session("00000000-0000-4000-8000-000000000003").as_bytes());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    assert!(seed.status_text().unwrap().contains(&field));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn quota_sources_settle_and_disclose() {
    require_case("task_runtime::tests::codex_writer_cases::quota_sources_settle_and_disclose");
    let _serial = serial_case();
    for source in ["turn.failed", "error", "stderr", "stderr-with-gap"] {
        let ctx = Ctx::new(source);
        let seed = seed(&ctx);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        let repeats = if source == "stderr-with-gap" { 65 } else { 1 };
        let input = [session(SESSION), MESSAGE.repeat(repeats), TERMINAL.into()].concat();
        let (first, rest) = input.as_bytes().split_at(12);
        driver.capture(first);
        assert!(seed.status_text().unwrap().contains("\"session_id\":null"));
        driver.capture(rest);
        let label = match source {
            "stderr" => {
                driver.capture_stderr(&[STDERR_QUOTA, b"\n"].concat());
                "stderr".to_owned()
            }
            "stderr-with-gap" => {
                driver.capture_stderr(STDERR_QUOTA);
                String::new()
            }
            _ => {
                driver.capture(quota(source).as_bytes());
                format!("stream:{source}")
            }
        };
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        assert_eq!(seed.task_status().as_deref(), Some("failed"));
        let status = seed.status_text().unwrap();
        assert!(status.contains(&format!("\"session_id\":\"{SESSION}\"")));
        let fact = seed
            .store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap();
        if label.is_empty() {
            assert!(!status.contains("\"category\":\"usage_limit\""));
            assert!(fact.is_none());
        } else {
            assert!(status.contains(&format!("\"source\":\"{label}\"")));
            assert!(fact.is_some());
        }
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn capture_edge_cases_settle_without_quota_evidence() {
    require_case(
        "task_runtime::tests::codex_writer_cases::capture_edge_cases_settle_without_quota_evidence",
    );
    let _serial = serial_case();
    for (name, id, tail, loss, want) in [
        (
            "malformed",
            SESSION,
            "{\"type\":{}}\n".into(),
            CaptureLoss::None,
            "failed",
        ),
        (
            "unterminated",
            SESSION,
            "{\"type\":\"turn.failed\"}".into(),
            CaptureLoss::None,
            "failed",
        ),
        ("loss", SESSION, String::new(), CaptureLoss::Stall, "failed"),
        (
            "opaque-id",
            "opaque",
            String::new(),
            CaptureLoss::None,
            "completed",
        ),
        (
            "large-diagnostic",
            SESSION,
            quota("turn.failed").trim_end().to_owned() + &" ".repeat(1 << 20) + "\n",
            CaptureLoss::None,
            "failed",
        ),
    ] {
        let ctx = Ctx::new(name);
        let seed = seed(&ctx);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(
            [session(id), MESSAGE.into(), TERMINAL.into()]
                .concat()
                .as_bytes(),
        );
        for chunk in tail.as_bytes().chunks(4096) {
            driver.capture(chunk);
        }
        assert_settlement(&mut driver, &seed, loss, want);
        let field = if id == SESSION {
            format!("\"session_id\":\"{SESSION}\"")
        } else {
            "\"session_id\":null".into()
        };
        assert!(seed.status_text().unwrap().contains(&field), "{name}");
    }
    oversized_stderr_settles_by_backend();
}

fn oversized_stderr_settles_by_backend() {
    use super::{
        driver::{init_line, result_line},
        writer_cases::seeded,
    };

    for (claude, ending, want) in [
        (false, &b"\n"[..], "failed"),
        (false, &b""[..], "failed"),
        (true, &b"\n"[..], "completed"),
        (true, &b""[..], "completed"),
    ] {
        let (ctx, seed) = if claude {
            seeded("large-stderr-claude")
        } else {
            let ctx = Ctx::new("large-stderr-codex");
            let seed = seed(&ctx);
            (ctx, seed)
        };
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        let input = if claude {
            [init_line(), result_line("\"done\"")].concat()
        } else {
            [session(SESSION), MESSAGE.into(), TERMINAL.into()]
                .concat()
                .into_bytes()
        };
        driver.capture(&input);
        for chunk in [STDERR_QUOTA, &vec![b' '; 65_536], ending]
            .concat()
            .chunks(4096)
        {
            driver.capture_stderr(chunk);
        }
        assert_settlement(&mut driver, &seed, CaptureLoss::None, want);
    }
}

fn assert_settlement(driver: &mut Driver, seed: &Seed, loss: CaptureLoss, want: &str) {
    assert!(driver.finish(ProcessExit::Code(0), loss).terminal);
    assert_eq!(
        seed.task_status().as_deref(),
        Some(want),
        "{}",
        seed.root.display()
    );
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    assert!(
        seed.store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap()
            .is_none()
    );
}
