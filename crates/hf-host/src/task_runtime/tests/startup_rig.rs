#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Rigs for the shared startup budget: an owner with delayed stages and an injected startup
//! deadline, and a bare writer thread driven by the test as owner.
use super::{
    harness::{Ctx, Retained, Script, Seed, WriterConfig, channel_pair},
    thread_writer::{Install, ThreadWriter},
};
use crate::task_runtime::{
    EnvironmentSender, Error, HeldRoot, IntentSender, OwnerEntry, Writer, WriterEntry, io,
    owner_runtime::Runtime,
    seams::{self, install_diag},
    writer_cause::TagParser,
    writer_runtime::run_entry,
    writer_slot::WriterSlot,
};
use hf_domain::{
    ownership::OwnerClaim,
    task_runtime::{
        WriterAcknowledgement, WriterBootstrap, WriterCommand, WriterEnvelope, WriterOperation,
        WriterOutcome,
    },
};
use hf_interfaces::task_runtime::{
    decode_not_started, decode_started, decode_writer_ack, decode_writer_ready,
    encode_writer_command,
};
use hf_platform::task_runtime::channel::Channel;
use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(super) fn secs(value: f64) -> Duration {
    Duration::from_secs_f64(value)
}

/// Pauses at the stages around the owner's startup. All are real sleeps.
#[derive(Clone, Copy, Default)]
pub(super) struct Delays {
    /// Before the dispatcher sends the invitation (owner entry).
    pub(super) invitation: Duration,
    /// Between the intent and the first environment frame.
    pub(super) environment: Duration,
    /// Before the writer thread starts, so before its ready frame.
    pub(super) writer_ready: Duration,
    /// How long the writer thread lingers after it has finished.
    pub(super) writer_exit: Duration,
}

struct Lingering(Duration);
impl Drop for Lingering {
    fn drop(&mut self) {
        std::thread::sleep(self.0);
    }
}
fn delayed(install: Install, delays: Delays) -> Install {
    Box::new(move || {
        std::thread::sleep(delays.writer_ready);
        let mut guards = install();
        guards.push(Box::new(Lingering(delays.writer_exit)) as Box<dyn Any>);
        guards
    })
}

/// What the dispatcher received as the owner's reply.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Reply {
    Started,
    NotStarted,
    Nothing,
}
pub(super) fn reply_kind(frame: Option<Vec<u8>>) -> Reply {
    let Some(frame) = frame else {
        return Reply::Nothing;
    };
    let payload = io::payload(&frame).unwrap_or(&[]);
    if decode_not_started(payload).is_ok() {
        Reply::NotStarted
    } else if decode_started(payload).is_ok() {
        Reply::Started
    } else {
        Reply::Nothing
    }
}

/// The dispatcher of one launch with a pause before the invitation and the environment.
fn dispatch(mut channel: Channel, seed: &Seed, delays: Delays) -> JoinHandle<Option<Vec<u8>>> {
    let (payload, intent, env) = (
        seed.preparation.payload.clone(),
        seed.intent.clone(),
        seed.env.clone(),
    );
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(90);
        std::thread::sleep(delays.invitation);
        io::send(&mut channel, io::frame(payload), end).ok()?;
        let mut sender = IntentSender::new(intent).ok()?;
        while let Some(frame) = sender.next_frame().ok()? {
            io::send(&mut channel, frame, end).ok()?;
        }
        io::send(&mut channel, io::frame(b"HFTI-END\x01".to_vec()), end).ok()?;
        std::thread::sleep(delays.environment);
        let mut sender = EnvironmentSender::new(env).ok()?;
        while let Some(frame) = sender.next_frame().ok()? {
            io::send(&mut channel, frame, end).ok()?;
        }
        io::receive(&mut channel, end).ok()
    })
}

/// One owner over a channel pair, a writer thread and a dispatcher thread.
pub(super) struct OwnerRig {
    pub(super) runtime: Runtime,
    reply: Option<JoinHandle<Option<Vec<u8>>>>,
    _hooks: Vec<Box<dyn Any>>,
}
impl OwnerRig {
    /// Builds the owner with `startup` as its shared deadline; the entry waits for the
    /// invitation under the same deadline, as `run_owner` does.
    pub(super) fn start(
        ctx: &Ctx,
        seed: &Seed,
        config: &WriterConfig,
        script: &Rc<Script>,
        delays: Delays,
        startup: Instant,
    ) -> Result<Self, Error> {
        let (dispatcher_end, owner_end) = channel_pair();
        let reply = dispatch(dispatcher_end, seed, delays);
        let slot = slot_hook(ctx, seed, config, delays);
        let hooks: Vec<Box<dyn Any>> = vec![
            Box::new(seams::install_caller(ctx.scripted.hook())),
            Box::new(seams::install_owner(script.hook())),
            Box::new(seams::install_slot(slot)),
        ];
        let entry = OwnerEntry::for_test(&seed.root, seed.owner.clone(), owner_end, startup);
        match entry {
            Ok(entry) => Ok(Self {
                runtime: Runtime::with_startup(entry, startup),
                reply: Some(reply),
                _hooks: hooks,
            }),
            Err(error) => {
                let _ = reply.join();
                Err(error)
            }
        }
    }
    /// Cleans up the runtime, releases the channels and returns the dispatcher's reply frame.
    pub(super) fn finish(mut self, ctx: &Ctx) -> Option<Vec<u8>> {
        ctx.cleanup.owner(&mut self.runtime);
        let Self { runtime, reply, .. } = self;
        drop(runtime);
        reply.and_then(|handle| handle.join().expect("dispatcher thread"))
    }
}
fn slot_hook(ctx: &Ctx, seed: &Seed, config: &WriterConfig, delays: Delays) -> Rc<seams::SlotHook> {
    let (config, scripted, test) = (config.clone(), ctx.scripted.clone(), ctx.chain.test.clone());
    let (root, payload) = (seed.root.clone(), seed.preparation.payload.clone());
    Rc::new(move |entry, claim| {
        let bootstrap = WriterBootstrap {
            root: root.to_str().unwrap().to_owned(),
            invitation: entry.invitation().clone(),
            owner: claim.clone(),
            writer: test.clone(),
        };
        let (owner_end, writer_end) = channel_pair();
        let release = Arc::new(AtomicBool::new(false));
        let install = delayed(config.installer(scripted.clone(), release.clone()), delays);
        let thread = ThreadWriter::spawn_prepared(
            root.clone(),
            bootstrap,
            (writer_end, owner_end),
            release,
            install,
            payload.clone(),
        )?;
        Ok(WriterSlot::Thread(Box::new(thread)))
    })
}

/// A writer thread running the production `run_entry` with a chosen startup window; the
/// test plays the owner over the other end of the channel.
pub(super) struct WriterRig {
    owner: Option<Channel>,
    pub(super) envelope: Option<WriterEnvelope>,
    handle: Option<JoinHandle<Option<i32>>>,
    release: Arc<AtomicBool>,
    diag: Arc<Mutex<Vec<u8>>>,
    pub(super) began: Instant,
}
impl WriterRig {
    pub(super) fn spawn(ctx: &Ctx, seed: &Seed, config: &WriterConfig, startup: Duration) -> Self {
        let claim = OwnerClaim {
            owner: seed.binding.operation.clone(),
            nonce: seed.invitation.reservation.clone(),
            process: ctx.chain.parent.clone(),
        };
        let bootstrap = WriterBootstrap {
            root: seed.root.to_str().unwrap().into(),
            invitation: seed.invitation.clone(),
            owner: claim,
            writer: ctx.chain.test.clone(),
        };
        let (owner_end, writer_end) = channel_pair();
        let release = Arc::new(AtomicBool::new(false));
        let install = config.installer(ctx.scripted.clone(), release.clone());
        let diag = Arc::new(Mutex::new(Vec::new()));
        let (sink, request) = (diag.clone(), seed.preparation.clone());
        let handle = std::thread::spawn(move || {
            let began = Instant::now();
            let _diag = install_diag(Rc::new(move |line| {
                sink.lock().unwrap().extend_from_slice(line);
            }));
            let _guards = install();
            let run = catch_unwind(AssertUnwindSafe(|| {
                let hold = HeldRoot::open(
                    std::path::Path::new(&bootstrap.root),
                    &bootstrap.invitation,
                    began + Duration::from_secs(20),
                )
                .ok()?;
                let end = began + Duration::from_secs(20);
                let writer = Writer::open(hold, &request, &bootstrap.owner, end).ok()?;
                let entry = WriterEntry::for_test(writer, bootstrap, writer_end).ok()?;
                Some(run_entry(entry, began + startup))
            }));
            match run {
                Ok(code) => Some(code.unwrap_or(1)),
                Err(payload) if payload.is::<Retained>() => None,
                Err(payload) => resume_unwind(payload),
            }
        });
        Self {
            owner: Some(owner_end),
            envelope: None,
            handle: Some(handle),
            release,
            diag,
            began: Instant::now(),
        }
    }
    fn channel(&mut self) -> &mut Channel {
        self.owner.as_mut().expect("owner end")
    }
    /// The writer's ready frame, as the owner admits it.
    pub(super) fn ready(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        let frame = io::receive(self.channel(), end).expect("ready frame");
        let ready = decode_writer_ready(io::payload(&frame).unwrap()).expect("ready");
        self.envelope = Some(WriterEnvelope {
            binding: ready.binding,
            owner: ready.owner,
            writer: ready.writer,
            revision: ready.revision,
            ownership_revision: ready.ownership_revision,
        });
    }
    pub(super) fn send_intent(&mut self, seed: &Seed) {
        let end = Instant::now() + Duration::from_secs(20);
        let mut sender = IntentSender::new(seed.intent.clone()).unwrap();
        while let Some(frame) = sender.next_frame().unwrap() {
            io::send(self.channel(), frame, end).expect("intent frame");
        }
        io::send(self.channel(), io::frame(b"HFTI-END\x01".to_vec()), end).expect("intent end");
    }
    pub(super) fn ack_within(&mut self, within: Duration) -> Result<WriterAcknowledgement, Error> {
        let frame = io::receive(self.channel(), Instant::now() + within)?;
        decode_writer_ack(io::payload(&frame)?).map_err(|_| Error::Refused)
    }
    /// The raw reply frame of a command, bounded by `within`.
    pub(super) fn reply_within(&mut self, within: Duration) -> Result<Vec<u8>, Error> {
        io::receive(self.channel(), Instant::now() + within)
    }
    pub(super) fn send(&mut self, operation: WriterOperation) {
        let (revision, ownership) = operation
            .revision_delta(WriterOutcome::Plain)
            .unwrap_or((0, 0));
        let envelope = self.envelope.clone().expect("ready");
        let bytes = encode_writer_command(&WriterCommand {
            envelope: envelope.clone(),
            operation,
        })
        .unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        io::send(self.channel(), io::frame(bytes), end).expect("command frame");
        let next = self.envelope.as_mut().unwrap();
        next.revision = envelope.revision + revision;
        next.ownership_revision = envelope.ownership_revision + ownership;
    }
    /// The source tag the writer printed when it failed, with the time it took to appear.
    pub(super) fn wait_tag(&self, within: Duration) -> Option<(&'static str, Duration)> {
        let end = Instant::now() + within;
        loop {
            let mut parser = TagParser::default();
            parser.feed(&self.diag.lock().unwrap());
            if let Some(tag) = parser.tag() {
                return Some((tag, self.began.elapsed()));
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for WriterRig {
    fn drop(&mut self) {
        self.owner = None;
        self.release.store(true, Ordering::Release);
        let end = Instant::now() + Duration::from_secs(15);
        while self.handle.as_ref().is_some_and(|h| !h.is_finished()) {
            if Instant::now() >= end {
                eprintln!("writer rig thread could not be released; aborting");
                std::process::abort();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
