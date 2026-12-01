use super::{Budget, cursor, gates::Gates, scratch, settle, start};
use crate::support::{Guard, Scratch, alive};
use hf_domain::task_watch::WatchCursor;
use std::{
    fs,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

const PULSES: usize = 28;
const REQUIRED: usize = 20;

pub fn check(budget: &Budget) {
    let scratch = scratch("watch-pulse");
    let _retain = super::RetainFailure(&scratch);
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let mut gates = Gates::new(scratch.gate("b"), scratch.gate("z"));
    let steps = format!(
        "read,init,lines:2,gate:a,{}gate:z,result,eofwait,exit:0",
        "gate:b,burst:4,".repeat(PULSES)
    );
    let task = start(&scratch, &mut guard, &gate, &steps, budget);
    let raw = scratch.payload().join("stdout.raw");
    let mut current = cursor::quiet(&scratch, cursor::baseline(&scratch, budget), budget);
    guard
        .connection
        .as_mut()
        .unwrap()
        .set_write_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    guard.connection.as_mut().unwrap().write_all(b"1").unwrap();
    let mut counted = 0;
    for pulse in 0..PULSES {
        gates.accept(false, budget.end(Duration::from_secs(3)), budget);
        if counted >= REQUIRED {
            gates.release();
            continue;
        }
        catch_up(&scratch, &raw, budget);
        assert!(
            guard.recorded().iter().all(alive),
            "writer identity no longer matches"
        );
        let before = (size(&raw), scratch.out().len());
        let (next, scored) = interval(
            &scratch,
            &raw,
            &mut gates,
            &guard,
            &current,
            (pulse, before),
            budget,
        );
        current = next;
        counted += usize::from(scored);
    }
    assert!(
        counted >= REQUIRED,
        "only {counted} of {PULSES} positive overlap intervals"
    );
    gates.accept(true, budget.end(Duration::from_secs(3)), budget);
    gates.release();
    settle(&scratch, &mut guard, &task, budget);
    gates.disarm();
    assert_eq!(fs::read(&raw).unwrap(), scratch.out(), "raw/fake log loss");
    assert!(
        fs::read(raw.with_file_name("loss.raw")).unwrap().is_empty(),
        "raw loss recorded"
    );
    scratch.keep.set(false);
    eprintln!("C5 counted output/watch intervals: {counted}/{PULSES}");
}

fn interval(
    scratch: &Scratch,
    raw: &Path,
    gates: &mut Gates,
    guard: &Guard<'_>,
    current: &WatchCursor,
    sample: (usize, (u64, usize)),
    budget: &Budget,
) -> (WatchCursor, bool) {
    let (pulse, before) = sample;
    let mut current = current.clone();
    let mut candidate = None;
    for _ in 0..3 {
        let mut child = cursor::watch(scratch, Some(&current), 2);
        if child.opened(scratch, budget) {
            candidate = Some(child);
            break;
        }
        let reply = child.within(budget, Duration::from_millis(4500));
        assert_eq!(
            cursor::state(&reply),
            "changed",
            "early held reply: {reply:?}"
        );
        current = cursor::healthy(&reply, scratch, &current, 2);
    }
    let mut child = candidate.expect("no witnessed held pulse watch");
    let ready = Instant::now();
    assert!(child.pending());
    let (released, written) = gates.release();
    let end = budget.end(Duration::from_secs(2));
    loop {
        if size(raw) > before.0 && scratch.out().len() > before.1 {
            break;
        }
        assert!(
            Instant::now() < end,
            "no raw/mirror growth for pulse {pulse}"
        );
        budget.wait(end, "pulse raw/mirror growth", Duration::from_millis(5));
    }
    let after = (size(raw), scratch.out().len());
    let growth = Instant::now();
    let pending = child.pending();
    let checked = Instant::now();
    assert!(
        guard.recorded().iter().all(alive),
        "owner/writer/agent identity lost during pulse"
    );
    let reply = child.within(budget, Duration::from_millis(4500));
    let next = cursor::healthy(&reply, scratch, &current, 2);
    assert!(
        ready <= released
            && released <= written
            && written <= growth
            && growth <= checked
            && checked <= reply.ended
    );
    eprintln!(
        "C5 pulse={pulse} bytes_before={before:?} bytes_after={after:?} ready={ready:?} release={released:?} written={written:?} growth={growth:?} pending={pending} checked={checked:?} reply={:?} state={} elapsed={:?}",
        reply.ended,
        cursor::state(&reply),
        reply.elapsed()
    );
    (next, pending)
}
fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}
fn catch_up(scratch: &Scratch, raw: &Path, budget: &Budget) {
    let end = budget.end(Duration::from_secs(3));
    loop {
        let logged = scratch.out().len() as u64;
        if size(raw) == logged {
            return;
        }
        assert!(Instant::now() < end, "raw failed to catch up at held gate");
        budget.wait(end, "raw catch-up", Duration::from_millis(10));
    }
}
