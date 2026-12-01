use super::{Budget, cursor, scratch, settle, start};
use crate::support::Guard;
use std::{
    io::Write,
    time::{Duration, Instant},
};

pub fn check(budget: &Budget) {
    let scratch = scratch("watch-wake");
    let _retain = super::RetainFailure(&scratch);
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let task = start(
        &scratch,
        &mut guard,
        &gate,
        "read,init,lines:2,gate:a,result,eofwait,exit:0",
        budget,
    );
    let mut current = cursor::quiet(&scratch, cursor::baseline(&scratch, budget), budget);
    let mut witnessed = None;
    for _ in 0..3 {
        let mut child = cursor::watch(&scratch, Some(&current), 15);
        if child.opened(&scratch, budget) {
            witnessed = Some(child);
            break;
        }
        let reply = child.within(budget, Duration::from_millis(17500));
        assert_eq!(cursor::state(&reply), "changed", "early exit: {reply:?}");
        current = cursor::healthy(&reply, &scratch, &current, 15);
    }
    let mut child = witnessed.expect("no held database-open terminal watch");
    assert!(child.pending());
    let released = Instant::now();
    guard
        .connection
        .as_mut()
        .unwrap()
        .set_write_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    guard.connection.as_mut().unwrap().write_all(b"1").unwrap();
    let written = Instant::now();
    let end = child
        .deadline(budget, Duration::from_millis(17500))
        .min(released + Duration::from_secs(5));
    let reply = child.finish(end, budget);
    assert!(
        reply.ended.duration_since(released) <= Duration::from_secs(5),
        "{reply:?}"
    );
    assert!(reply.ended >= written);
    assert_eq!(cursor::state(&reply), "changed", "{reply:?}");
    cursor::healthy(&reply, &scratch, &current, 15);
    eprintln!(
        "C5 terminal release={released:?} written={written:?} reply={:?}",
        reply.ended
    );
    settle(&scratch, &mut guard, &task, budget);
    let final_cursor = cursor::baseline(&scratch, budget);
    let reply =
        cursor::watch(&scratch, Some(&final_cursor), 1).within(budget, Duration::from_millis(3500));
    assert_eq!(cursor::state(&reply), "timeout", "{reply:?}");
    cursor::healthy(&reply, &scratch, &final_cursor, 1);
    let reply =
        cursor::watch(&scratch, Some(&final_cursor), 0).within(budget, Duration::from_millis(2500));
    assert_eq!(cursor::state(&reply), "timeout", "{reply:?}");
    cursor::healthy(&reply, &scratch, &final_cursor, 0);
    cursor::invalids(&scratch, &final_cursor, budget);
    scratch.keep.set(false);
}
