mod real;
#[path = "../../ctl/store_history.rs"]
mod store_history;
#[path = "../../ctl/store_pending.rs"]
mod store_pending;
#[path = "../../ctl/store_reads.rs"]
mod store_reads;
#[path = "../../ctl/store_statistics.rs"]
mod store_statistics;
use super::{
    cancel_subprocess::require_case,
    codex_stream_cases::{MESSAGE, SESSION, TERMINAL, session},
    codex_writer_cases::{declaration_seed, prepare},
    harness::{
        Act, Ctx, Outcome, Script, Seed, WriterConfig, deadline, drive_case, start_owner, with_case,
    },
    serial_case,
};
use crate::task_runtime::{
    dispatch_child::Reply, dispatch_policy::environment_for, dispatch_request::configured_roots,
    seams::OwnerPoint,
};
use hf_application::digest::DigestPort;
use hf_domain::{
    launch_options::{Freedom, LaunchBackend::Codex, LaunchOptions},
    task_lifecycle::CancelRequest,
};
use hf_platform::backend_launch::{BackendProgram, observe_selection};
use hf_storage::Sha256Digest;
use std::{cell::Cell, ffi::OsString, fs, rc::Rc, time::Duration};

fn seed(ctx: &Ctx, prompt: &str, version: &str, warning: &str, steps: &str) -> Seed {
    let transcript = [session(SESSION), MESSAGE.into(), TERMINAL.into()].concat();
    ctx.fake.install_codex(version, warning, steps, &transcript);
    let config = ctx.dir.join("config.toml");
    fs::write(
        &config,
        "[sandbox_workspace_write]\nwritable_roots = ['/original']\n",
    )
    .unwrap();
    let (environment, encoded) = environment_for(
        Codex,
        [
            ("PATH".into(), ctx.fake.bin.as_os_str().to_owned()),
            ("HOME".into(), ctx.dir.as_os_str().to_owned()),
            ("CODEX_HOME".into(), ctx.dir.as_os_str().to_owned()),
            ("LC_ALL".into(), OsString::from("C")),
            ("OPENAI_API_KEY".into(), "excluded".into()),
            ("HARFLOW_TASK_ID".into(), "excluded".into()),
            ("UNLISTED".into(), "excluded".into()),
        ],
    )
    .unwrap();
    let os: Vec<(OsString, OsString)> = environment
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect::<Vec<_>>();
    let roots = configured_roots(Codex, &os);
    assert_eq!(roots, ["/original"]);
    let mut seed = declaration_seed(
        ctx,
        prompt,
        roots,
        LaunchOptions {
            freedom: Freedom::WriteInRepo,
            ..LaunchOptions::legacy()
        },
    );
    bind_environment(&mut seed, environment, encoded, &os);
    prepare(&seed);
    fs::write(
        config,
        "[sandbox_workspace_write]\nwritable_roots = ['/edited']\n",
    )
    .unwrap();
    seed
}

fn bind_environment(
    seed: &mut Seed,
    environment: Vec<(String, String)>,
    encoded: Vec<u8>,
    os: &[(OsString, OsString)],
) {
    seed.invitation.backend =
        observe_selection(BackendProgram::Codex, os, &Sha256Digest, deadline()).unwrap();
    seed.invitation.environment_digest = Sha256Digest.digest_parts(&[&encoded]);
    seed.env = environment;
    let declared = hf_interfaces::task_runtime::decode_production_invitation_with(
        &Sha256Digest,
        &seed.preparation.payload,
    )
    .unwrap()
    .declared()
    .unwrap();
    seed.preparation.payload = hf_interfaces::task_runtime::encode_declared_launch(
        &Sha256Digest,
        &seed.invitation,
        &declared,
    )
    .unwrap();
    seed.preparation.digest = Sha256Digest.digest_parts(&[&seed.preparation.payload]);
}

fn drive(ctx: &Ctx, seed: &Seed, script: Rc<Script>) -> Reply {
    let case = start_owner(ctx, seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(ctx, case, |case| drive_case(&mut case.runtime));
    assert_eq!(outcome, Outcome::Settled(0));
    reply.unwrap().unwrap()
}

fn assert_environment(ctx: &Ctx, mode: &str) {
    // The system python3 launcher adds these before the script can observe its environment.
    let launcher = [
        "CPATH",
        "LIBRARY_PATH",
        "MANPATH",
        "SDKROOT",
        "__CF_USER_TEXT_ENCODING",
    ];
    let recorded = fs::read_to_string(ctx.fake.bin.join(format!("{mode}.env"))).unwrap();
    let names: Vec<_> = recorded
        .lines()
        .filter(|name| !launcher.contains(name))
        .collect();
    assert_eq!(names, ["CODEX_HOME", "HOME", "LC_ALL", "PATH"]);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn codex_starts_and_settles() {
    require_case("task_runtime::tests::codex_process_cases::codex_starts_and_settles");
    let _serial = serial_case();
    let long = "a".repeat(33 * 1024);
    for (prompt, exit, status) in [
        ("Inspect the repository.", "0", "completed"),
        (&long, "0", "completed"),
        ("-", "1", "failed"),
    ] {
        let ctx = Ctx::new("codex-run");
        let seed = seed(&ctx, prompt, "codex-cli 0.179.0\n", "warning\n", exit);
        assert!(
            matches!(drive(&ctx, &seed, Rc::default()), Reply::Started(id) if id == seed.binding.task.as_str())
        );
        assert_eq!(seed.task_status().as_deref(), Some(status));
        let text = seed.status_text().unwrap();
        assert!(text.contains(SESSION), "{text}");
        assert!(text.contains("/original"), "{text}");
        assert_environment(&ctx, "probe");
        assert_environment(&ctx, "run");
        let args = fs::read(ctx.fake.bin.join("run.args")).unwrap();
        let stdin = fs::read(ctx.fake.bin.join("stdin")).unwrap();
        assert_eq!(
            args.split(|byte| *byte == 0).next_back().unwrap(),
            if prompt == "-" || prompt == long {
                b"-"
            } else {
                prompt.as_bytes()
            }
        );
        assert_eq!(
            stdin,
            if prompt == "-" || prompt == long {
                prompt.as_bytes()
            } else {
                b""
            }
        );
        assert_finished_reads(&seed, status);
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn unsupported_codex_is_definitely_not_started() {
    require_case(
        "task_runtime::tests::codex_process_cases::unsupported_codex_is_definitely_not_started",
    );
    let _serial = serial_case();
    for warning in ["", "warning\n"] {
        let ctx = Ctx::new("codex-refuse");
        let seed = seed(&ctx, "Inspect.", "codex-cli 0.178.0\n", warning, "0");
        assert!(
            matches!(drive(&ctx, &seed, Rc::default()), Reply::NotStarted(reason) if reason == "unsupported_version")
        );
        assert_environment(&ctx, "probe");
        assert!(!ctx.fake.bin.join("run.args").exists());
        assert_eq!(seed.task_status(), None);
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn codex_cancels_with_term_and_kill() {
    require_case("task_runtime::tests::codex_process_cases::codex_cancels_with_term_and_kill");
    let _serial = serial_case();
    for (steps, exit) in [("term", -15), ("kill", -9)] {
        let ctx = Ctx::new("codex-cancel");
        let seed = seed(&ctx, "Inspect.", "codex-cli 0.179.0\n", "", steps);
        let script = cancellation(&ctx, &seed, true);
        assert!(matches!(drive(&ctx, &seed, script), Reply::Started(_)));
        assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
        let status = seed.status_text().unwrap();
        assert!(
            status.contains(&format!("\"exit_code\":{exit}")),
            "{status}"
        );
    }
}

fn cancellation(ctx: &Ctx, seed: &Seed, gated: bool) -> Rc<Script> {
    let cleanup = ctx.cleanup.clone();
    let probe = seed.probe.clone();
    let requested = Cell::new(false);
    Rc::new(Script::default()).on(
        OwnerPoint::BeforeCancelPoll,
        Act::Pause(Box::new(move |_| {
            if requested.replace(true) {
                return;
            }
            if gated {
                assert!(
                    cleanup
                        .gates
                        .borrow_mut()
                        .connect("a", Duration::from_secs(5))
                );
            }
            probe
                .store()
                .request_cancel(
                    &CancelRequest {
                        binding: probe.binding.clone(),
                        reason: "user_requested".into(),
                        requested_at: "2026-11-20T10:02:00Z".into(),
                    },
                    deadline(),
                )
                .unwrap();
        })),
    )
}

fn assert_finished_reads(seed: &Seed, status: &str) {
    use hf_application::ctl::task_reads::{self, EventCursorArg, EventsRequest, Reads};
    use hf_domain::{
        ctl::{caller::EnvMarkers, state_root::StateRoot},
        event_read::EventFilter,
    };

    let reads = Reads {
        roots: &store_reads::FsRoots,
        store: &store_reads::SnapshotStore,
        process: &hf_platform::process::PsProcessView::system(),
        markers: EnvMarkers::default(),
        deadline: deadline(),
    };
    let root = StateRoot::from_normalized(seed.root.to_str().unwrap().into());
    let id = &seed.binding.task;
    let reported = task_reads::status(&reads, &root, id.as_str()).unwrap();
    let facts = reported.view.record.facts;
    assert_eq!(facts.id, *id);
    assert_eq!(facts.backend, "codex");
    assert_eq!(facts.session_id.as_deref(), Some(SESSION));
    assert_eq!(facts.status, status);
    let rows = task_reads::list(&reads, &root, None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].record.facts, facts);
    let request = EventsRequest {
        task_id: id.as_str().into(),
        limit: 100,
        filter: EventFilter::All,
        from_oldest: true,
        cursor: EventCursorArg::Absent,
    };
    let result = task_reads::events(&reads, &root, &request, &|_| true).unwrap();
    assert!(
        result
            .page
            .events
            .iter()
            .any(|event| event.kind.as_deref() == Some("task_started"))
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn claude_dispatch_inventories_a_finished_codex_run() {
    use crate::task_runtime::{Error, run_for_ctl_exit, seams};
    use hf_domain::ctl::state_root::StateRoot;
    use std::os::unix::fs::MetadataExt;

    require_case(
        "task_runtime::tests::codex_process_cases::claude_dispatch_inventories_a_finished_codex_run",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("codex-then-claude");
    let seed = seed(&ctx, "Inspect.", "codex-cli 0.179.0\n", "", "0");
    assert!(matches!(
        drive(&ctx, &seed, Rc::default()),
        Reply::Started(_)
    ));
    assert_eq!(seed.task_status().as_deref(), Some("completed"));

    let reached = Rc::new(Cell::new(false));
    let observed = reached.clone();
    let _hooks = super::harness::dispatcher_hooks(
        &ctx,
        Some(Rc::new(move |point, _| {
            if point == seams::DispatchPoint::AfterT0 {
                observed.set(true);
                return Err(Error::Refused);
            }
            Ok(())
        })),
    );
    let caller = super::control_busy::synthetic_caller(fs::metadata(&ctx.dir).unwrap().uid());
    let _caller = seams::install_caller(Rc::new(move |_, _| Ok(caller.clone())));
    let root = StateRoot::from_normalized(seed.root.to_str().unwrap().into());
    assert!(run_for_ctl_exit(&root, &super::harness::request(&ctx)).is_err());
    assert!(
        reached.get(),
        "the Claude dispatch recorded its launch intent"
    );
    assert_eq!(ctx.fake.starts(), 0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn internal_dispatch_preflights_before_t0() {
    use crate::task_runtime::{Error, run_for_ctl_exit, seams};
    use hf_application::ctl::task_run::RunFailure;
    use hf_domain::ctl::state_root::StateRoot;

    require_case(
        "task_runtime::tests::codex_process_cases::internal_dispatch_preflights_before_t0",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("codex-dispatch");
    let _caller = seams::install_caller(ctx.scripted.hook());
    let _budget = seams::install_budget(Rc::new(|| Some(Duration::from_secs(40))));
    let admitted = Rc::new(Cell::new(false));
    let reached = admitted.clone();
    let _stop = seams::install_dispatch(Rc::new(move |point, _| {
        if point == seams::DispatchPoint::AfterT0 {
            reached.set(true);
            return Err(Error::Refused);
        }
        Ok(())
    }));
    let home = std::path::PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
    let config = home.join("config.toml");
    let root = StateRoot::from_normalized(ctx.root().to_str().unwrap().into());
    let mut request = super::harness::request(&ctx);
    request.backend = "codex".into();
    request.freedom = Some("write_in_repo".into());

    let oversized_root = "x".repeat(16_384);
    fs::write(
        &config,
        format!(
            "[sandbox_workspace_write]\nwritable_roots = ['/{}']\n",
            oversized_root
        ),
    )
    .unwrap();
    assert!(matches!(
        run_for_ctl_exit(&root, &request),
        Err(RunFailure::Refused(_))
    ));
    assert!(!admitted.get());
    assert!(!ctx.root().exists());

    fs::write(
        config,
        "[sandbox_workspace_write]\nwritable_roots = ['/original']\n",
    )
    .unwrap();
    assert!(matches!(
        run_for_ctl_exit(&root, &request),
        Err(RunFailure::Unknown(_))
    ));
    assert!(admitted.get());
    assert!(!home.join("bin/run.args").exists());
}
