//! Shared offline launch fixture and event assertions.
use super::{
    harness::{Ctx, Outcome, Script, Seed, WriterConfig, drive_case, start_owner, with_case},
    launch_seed::{Tamper, build, prepare},
};
use crate::task_runtime::dispatch_child::Reply;
use hf_domain::{
    event_read::{EventFilter, EventQuery},
    launch_options::LaunchOptions,
};
use std::rc::Rc;

pub(super) fn events(seed: &Seed) -> Vec<hf_application::event_read::EventRecord> {
    seed.store()
        .event_read(
            &EventQuery {
                task: seed.binding.task.clone(),
                limit: 100,
                filter: EventFilter::All,
                from_oldest: true,
                cursor: None,
            },
            super::harness::deadline(),
        )
        .unwrap()
        .events
}

pub(super) fn assert_sequence(seed: &Seed, kinds: &[&str]) {
    let records = events(seed);
    assert_eq!(records.len(), kinds.len());
    for (index, (record, kind)) in records.iter().zip(kinds).enumerate() {
        assert_eq!(record.seq, Some(index as u64 + 1));
        assert_eq!(record.kind.as_deref(), Some(*kind));
    }
}

pub(super) struct Ran {
    pub(super) ctx: Ctx,
    pub(super) seed: Seed,
    pub(super) outcome: Outcome,
    pub(super) input_bytes: u64,
    pub(super) input_closed: bool,
    pub(super) reply: Option<Result<Reply, crate::task_runtime::Error>>,
}
pub(super) fn run(name: &str, steps: &str, options: &LaunchOptions, prompt: &str) -> Ran {
    let ctx = Ctx::new(name);
    let seed = build(&ctx, steps, options, prompt, &Tamper::default());
    prepare(&seed).expect("T0");
    let script = Rc::new(Script::default());
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let ((outcome, input_bytes, input_closed), reply) = with_case(&ctx, case, |case| {
        let outcome = drive_case(&mut case.runtime);
        (outcome, case.runtime.input_bytes, case.runtime.input_closed)
    });
    Ran {
        ctx,
        seed,
        outcome,
        input_bytes,
        input_closed,
        reply,
    }
}
