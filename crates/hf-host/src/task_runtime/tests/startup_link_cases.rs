//! Writer attachment and later Ready faults retain distinct owner startup steps.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{
    ack_loss::{failure_of, is_unknown},
    burst_cases::raw_file,
    harness::{Ctx, Outcome, Script, WriterConfig, drive_case, start_owner, with_case},
    observer::observe,
    serial_case,
};
use crate::task_runtime::{
    Error, HeldRoot, WriterLink,
    owner_retain::{Phase as CausePhase, RetainCause, StartupStep},
    owner_runtime::Runtime,
    seams,
    writer_slot::WriterSlot,
};
use hf_application::{owner_runtime::DigestPort, process::IdentityPort as _};
use hf_domain::process::{ProcessExit, ProcessIdentity};
use hf_interfaces::task_runtime::encode_invitation;
use hf_platform::{
    process::{MacIdentity, OwnedSignal, RetainedOwnedChild, SignalOutcome, SpawnSpec},
    task_runtime::caller::CallerLink,
};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

fn install_link_slot(
    bad_attach: bool,
    wrong_owner: ProcessIdentity,
    seen: Rc<Cell<Option<bool>>>,
) -> seams::Installed<seams::SlotHook> {
    seams::install_slot(Rc::new(move |entry, claim| {
        let spec = SpawnSpec {
            executable: "/bin/sleep".into(),
            cwd: std::env::current_dir()?,
            args: vec!["60".into()],
            environment: Vec::new(),
            capture_limit: 0,
        };
        let child =
            RetainedOwnedChild::spawn(spec, &MacIdentity, Instant::now() + Duration::from_secs(2))?;
        let mut claim = claim.clone();
        if bad_attach {
            claim.process = wrong_owner.clone();
        }
        let link = WriterLink::attach(
            entry,
            claim,
            child,
            Instant::now() + Duration::from_secs(15),
        );
        seen.set(Some(link.is_uncertain()));
        Ok(WriterSlot::Link(Box::new(link)))
    }))
}

fn capture_link(runtime: &mut Runtime, path: &Path) -> Option<(Vec<u8>, &'static str, bool, bool)> {
    if let Some(WriterSlot::Link(link)) = &mut runtime.writer {
        let fault = match link.fault() {
            Some(Error::Refused) => "refused",
            Some(Error::Poisoned) => "poisoned",
            _ => "other",
        };
        let child = link.child();
        let identity = child.registered_identity().cloned();
        let end = Instant::now() + Duration::from_secs(2);
        let signal = identity.and_then(|identity| {
            child
                .request_signal(&identity, &MacIdentity, OwnedSignal::Kill, end)
                .ok()
        });
        while child.try_wait().ok() == Some(ProcessExit::Unobserved) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
        let exited = child.try_wait().ok() != Some(ProcessExit::Unobserved);
        return Some((
            std::fs::read(path).unwrap(),
            fault,
            signal == Some(SignalOutcome::Sent),
            exited,
        ));
    }
    None
}

fn link_seed(ctx: &Ctx) -> super::harness::Seed {
    let mut seed = ctx.seed_unprepared(
        "read,init,text,result,eofwait,exit:0",
        hf_backends::backend_launch::CLAUDE_VERSION,
        "Run the scripted task.",
    );
    seed.invitation.ctl = hf_platform::backend_launch::observe_binary_pin(
        Path::new("/bin/sleep"),
        &hf_storage::Sha256Digest,
        super::harness::deadline(),
    )
    .unwrap();
    let payload = encode_invitation(&seed.invitation).unwrap();
    seed.preparation.payload = payload.clone();
    seed.preparation.digest = hf_storage::Sha256Digest.digest_parts(&[&payload]);
    let hold = HeldRoot::open(&seed.root, &seed.invitation, super::harness::deadline()).unwrap();
    let deadline = super::harness::deadline();
    crate::task_runtime::prepare(&hold, &seed.preparation, &seed.intent, deadline, deadline)
        .unwrap();
    drop(hold);
    seed.owner = ctx.chain.test.clone();

    seed
}

fn link_cut(bad_attach: bool) {
    let ctx = Ctx::new("cause-writer-link");
    let seed = link_seed(&ctx);
    let script = Rc::new(Script::default());
    let mut case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    case.runtime.startup = Instant::now() + Duration::from_secs(20);
    let attached_uncertain = Rc::new(Cell::new(None));
    let slot = install_link_slot(
        bad_attach,
        ctx.chain.parent.clone(),
        attached_uncertain.clone(),
    );
    // The scripted ancestry is extended with the real child identity spawned above.
    let scripted = ctx.scripted.clone();
    let caller = seams::install_caller(Rc::new(move |pid, deadline| {
        let identity = MacIdentity
            .identity(pid)
            .ok_or_else(|| std::io::Error::other("missing child"))?;
        let mut observation = scripted.observe(std::process::id(), deadline)?;
        let uid = observation
            .chain
            .first()
            .ok_or_else(|| std::io::Error::other("missing owner"))?
            .uid;
        observation.chain.insert(
            0,
            CallerLink {
                identity,
                parent: std::process::id(),
                uid,
            },
        );
        Ok(observation)
    }));
    let snapshot = Rc::new(RefCell::new(None));
    let saved = snapshot.clone();
    let path = raw_file(&seed, "owner-retained.cause");
    let (hook, findings) = observe(
        ctx.cleanup.clone(),
        Duration::from_secs(40),
        move |runtime| {
            *saved.borrow_mut() = capture_link(runtime, &path);
        },
        |_| Some(()),
    );
    let _retained = seams::install_owner_retained(hook);
    let (outcome, reply) = with_case(&ctx, case, move |case| {
        let outcome = drive_case(&mut case.runtime);
        drop(caller);
        drop(slot);
        outcome
    });
    assert_eq!(outcome, Outcome::Retained);
    findings.take();
    assert_eq!(attached_uncertain.get(), Some(bad_attach));
    let (cause, fault, signalled, exited) = snapshot.borrow_mut().take().unwrap();
    assert!(signalled && exited, "the owned fixture child was reaped");
    assert_eq!(fault, if bad_attach { "refused" } else { "poisoned" });
    let step = if bad_attach {
        "writer_attach"
    } else {
        "writer_ready"
    };
    assert_eq!(cause, format!(
        "harflow-owner-retained-cause v2\nphase: start\nkind: poisoned\nerrno: -\nsource: -\nstartup_step: {step}\nend\n"
    ).as_bytes());
    let evidence = seed.evidence();
    assert_eq!(
        (evidence.ownership.phase, evidence.revision),
        (hf_domain::ownership::Phase::Prepared, 0)
    );
    assert_eq!(seed.task_status(), None);
    assert!(is_unknown(&failure_of(reply)));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn attachment_fault_records_writer_attach() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_link_cases::attachment_fault_records_writer_attach",
    );
    let _serial = serial_case();
    link_cut(true);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn later_ready_fault_records_writer_ready() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_link_cases::later_ready_fault_records_writer_ready",
    );
    let _serial = serial_case();
    link_cut(false);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn nonstartup_cause_uses_v1_even_with_a_step() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_link_cases::nonstartup_cause_uses_v1_even_with_a_step",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("cause-v1");
    let seed = ctx.seed(
        "read,init,text,result,eofwait,exit:0",
        hf_backends::backend_launch::CLAUDE_VERSION,
    );
    let script = Rc::new(Script::default());
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let path = raw_file(&seed, "owner-retained.cause");
    let (cause, _) = with_case(&ctx, case, |case| {
        case.runtime.initialize().unwrap();
        let cause = RetainCause::new(CausePhase::Tick, &Error::Poisoned)
            .with_startup_step(Some(StartupStep::RawReady));
        case.runtime.record_retained_cause(cause);
        std::fs::read(&path).unwrap()
    });
    assert_eq!(
        cause,
        b"harflow-owner-retained-cause v1\nphase: tick\nkind: poisoned\nerrno: -\nsource: -\nend\n"
    );
}
