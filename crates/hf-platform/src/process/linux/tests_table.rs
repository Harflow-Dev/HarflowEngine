//! `scan`, `chain` and the process view over synthetic tables and proc roots.
use super::{
    table::{ProcProcessView, ROW_CAP, chain, scan},
    test_support::{BOOT, TempRoot},
};
use hf_application::ctl::task_reads::{ProcessViewPort, ViewFailure};
use hf_domain::ctl::caller::PidObservation;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

fn later() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn table(rows: &[(u32, u32)]) -> HashMap<u32, u32> {
    rows.iter().copied().collect()
}

/// A root whose own pid sits at the bottom of `ancestors` (nearest first), ending at pid 1.
/// A fixture pid that is never the real test process's pid.
fn fp(pid: u32) -> u32 {
    if pid == std::process::id() {
        pid + 1_000_000
    } else {
        pid
    }
}

fn root_with_chain(ancestors: &[u32]) -> TempRoot {
    let root = TempRoot::with_boot();
    let me = std::process::id();
    let mut child = me;
    for parent in ancestors {
        root.add(child, *parent, 'S', 10);
        child = *parent;
    }
    root.add(child, 1, 'S', 10);
    root.add(1, 0, 'S', 1);
    root
}

#[test]
fn scan_reads_numeric_entries_and_skips_vanished_and_foreign_names() {
    let root = TempRoot::new();
    root.add(1, 0, 'S', 1);
    root.add(42, 1, 'S', 5);
    std::fs::create_dir(root.path().join("self")).unwrap();
    std::fs::create_dir(root.path().join("12x")).unwrap();
    // A process that vanished between listing and reading: its directory has no stat.
    std::fs::create_dir(root.path().join("99")).unwrap();
    let rows = scan(root.path(), later()).unwrap();
    assert_eq!(rows, table(&[(1, 0), (42, 1)]));
}

#[test]
fn scan_fails_on_malformed_unreadable_empty_and_expired() {
    let root = TempRoot::new();
    assert_eq!(scan(root.path(), later()), None, "empty table");
    root.add(1, 0, 'S', 1);
    assert!(scan(root.path(), later()).is_some());
    assert_eq!(scan(root.path(), Instant::now()), None, "expired deadline");
    assert_eq!(scan(&root.path().join("missing"), later()), None);

    root.write_stat(2, b"garbage");
    assert_eq!(scan(root.path(), later()), None, "malformed stat");
    root.add(2, 1, 'S', 1);
    assert!(scan(root.path(), later()).is_some());

    // A stat that is a directory fails with an error other than ENOENT or ESRCH.
    std::fs::remove_file(root.path().join("2/stat")).unwrap();
    std::fs::create_dir(root.path().join("2/stat")).unwrap();
    assert_eq!(scan(root.path(), later()), None, "unreadable stat");

    // A numeric entry that is not a directory is neither gone nor readable.
    let other = TempRoot::new();
    other.add(1, 0, 'S', 1);
    std::fs::write(other.path().join("77"), b"not a process").unwrap();
    assert_eq!(scan(other.path(), later()), None, "numeric file");
}

#[test]
fn scan_rejects_more_rows_than_the_cap() {
    let root = TempRoot::new();
    let total = ROW_CAP as u32;
    std::thread::scope(|scope| {
        for lane in 0..8 {
            let root = &root;
            scope.spawn(move || {
                for pid in (1..=total).filter(|pid| pid % 8 == lane) {
                    root.add(pid, 1, 'S', 1);
                }
            });
        }
    });
    assert_eq!(
        scan(root.path(), Instant::now() + Duration::from_secs(120))
            .unwrap()
            .len(),
        ROW_CAP
    );
    root.add(ROW_CAP as u32 + 1, 1, 'S', 1);
    assert_eq!(
        scan(root.path(), Instant::now() + Duration::from_secs(120)),
        None
    );
}

#[test]
fn chain_lists_ancestors_nearest_first_excluding_the_stopping_pid() {
    let rows = table(&[(100, 50), (50, 10), (10, 1), (1, 0)]);
    assert_eq!(chain(100, &rows, later()), Some(vec![50, 10]));
    assert_eq!(chain(10, &rows, later()), Some(vec![]));
    assert_eq!(chain(1, &rows, later()), Some(vec![]));
    assert_eq!(chain(7, &table(&[(7, 0)]), later()), Some(vec![]));
}

#[test]
fn chain_fails_on_missing_ancestors_cycles_and_expiry() {
    assert_eq!(
        chain(100, &table(&[(100, 50)]), later()),
        None,
        "missing intermediate"
    );
    assert_eq!(
        chain(100, &table(&[(50, 1)]), later()),
        None,
        "missing self"
    );
    assert_eq!(
        chain(100, &table(&[(100, 50), (50, 60), (60, 50)]), later()),
        None,
        "cycle"
    );
    assert_eq!(
        chain(100, &table(&[(100, 100)]), later()),
        None,
        "self parent"
    );
    assert_eq!(
        chain(100, &table(&[(100, 50), (50, 100)]), later()),
        None,
        "loop through self"
    );
    let rows = table(&[(100, 50), (50, 1)]);
    assert_eq!(chain(100, &rows, Instant::now()), None, "expired deadline");
}

#[test]
fn a_long_chain_is_walked_completely() {
    let mut rows = table(&[(1, 0), (2, 1)]);
    for pid in 3..=10_001u32 {
        rows.insert(pid, pid - 1);
    }
    let walked = chain(10_001, &rows, later()).unwrap();
    assert_eq!(walked.len(), 9_999);
    assert_eq!(walked.first(), Some(&10_000));
    assert_eq!(walked.last(), Some(&2));
}

#[test]
fn view_reports_the_complete_synthetic_chain() {
    let root = root_with_chain(&[fp(500), fp(300)]);
    let view = ProcProcessView::with_proc_root(root.path())
        .view(later())
        .unwrap();
    assert_eq!(view.pid, std::process::id());
    assert_eq!(view.ancestors, vec![fp(500), fp(300)]);
    assert_eq!(
        view.session,
        i64::from(nix::unistd::getsid(None).unwrap().as_raw())
    );
}

#[test]
fn view_over_a_deep_synthetic_root_succeeds() {
    let me = std::process::id();
    let ancestors: Vec<u32> = (1_000..1_201).rev().filter(|pid| *pid != me).collect();
    let root = root_with_chain(&ancestors);
    let view = ProcProcessView::with_proc_root(root.path())
        .view(later())
        .unwrap();
    assert_eq!(view.ancestors, ancestors);
}

#[test]
fn view_with_a_directly_pid_one_parent_has_no_ancestors() {
    let root = root_with_chain(&[]);
    let view = ProcProcessView::with_proc_root(root.path())
        .view(later())
        .unwrap();
    assert!(view.ancestors.is_empty());
}

#[test]
fn view_fails_closed_on_undecidable_tables() {
    let me = std::process::id();
    let view = |root: &TempRoot| ProcProcessView::with_proc_root(root.path()).view(later());

    // A hidden intermediate ancestor.
    let hidden = root_with_chain(&[fp(500), fp(300)]);
    std::fs::remove_dir_all(hidden.path().join(fp(500).to_string())).unwrap();
    assert_eq!(view(&hidden), Err(ViewFailure));

    // The calling process is not in the table.
    let absent = TempRoot::with_boot();
    absent.add(1, 0, 'S', 1);
    assert_eq!(view(&absent), Err(ViewFailure));

    // A cycle above the caller.
    let cycle = TempRoot::with_boot();
    cycle.add(me, fp(500), 'S', 1);
    cycle.add(fp(500), fp(600), 'S', 1);
    cycle.add(fp(600), fp(500), 'S', 1);
    assert_eq!(view(&cycle), Err(ViewFailure));

    // A malformed row anywhere.
    let malformed = root_with_chain(&[fp(500)]);
    malformed.write_stat(fp(4_000), b"not a stat line");
    assert_eq!(view(&malformed), Err(ViewFailure));

    // An empty table.
    assert_eq!(view(&TempRoot::with_boot()), Err(ViewFailure));
}

/// Makes `<pid>/stat` unreadable for this user. Returns false where permissions do not apply
/// (a superuser reads it anyway), so the caller skips the case.
fn deny(root: &TempRoot, pid: u32) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let stat = root.path().join(pid.to_string()).join("stat");
    std::fs::set_permissions(&stat, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::File::open(&stat).is_err()
}

#[test]
fn scan_skips_a_permission_denied_entry_and_keeps_every_other_row() {
    let root = TempRoot::new();
    root.add(1, 0, 'S', 1);
    root.add(42, 1, 'S', 5);
    root.add(77, 1, 'S', 5);
    if !deny(&root, 77) {
        return;
    }
    let rows = scan(root.path(), later()).unwrap();
    assert_eq!(rows, table(&[(1, 0), (42, 1)]));
}

#[test]
fn an_unrelated_hidden_process_does_not_fail_the_view() {
    let root = root_with_chain(&[fp(500)]);
    root.add(fp(4_000), 1, 'S', 1);
    if !deny(&root, fp(4_000)) {
        return;
    }
    let view = ProcProcessView::with_proc_root(root.path())
        .view(later())
        .unwrap();
    assert_eq!(view.ancestors, vec![fp(500)]);
}

#[test]
fn a_permission_denied_ancestor_fails_closed() {
    let root = root_with_chain(&[fp(500), fp(300)]);
    if !deny(&root, fp(500)) {
        return;
    }
    assert_eq!(
        ProcProcessView::with_proc_root(root.path()).view(later()),
        Err(ViewFailure)
    );
}

#[test]
fn view_with_an_expired_deadline_fails() {
    let root = root_with_chain(&[fp(500)]);
    let view = ProcProcessView::with_proc_root(root.path());
    assert_eq!(view.view(Instant::now()), Err(ViewFailure));
}

#[test]
fn view_observe_classifies_pids_over_a_synthetic_root() {
    let root = TempRoot::with_boot();
    root.add(42, 1, 'S', 5);
    root.add(43, 1, 'Z', 5);
    root.add(44, 1, 'X', 5);
    let view = ProcProcessView::with_proc_root(root.path());
    assert!(
        matches!(view.observe(42), PidObservation::Present(identity) if identity.pid() == 42 && identity.boot_uuid() == BOOT)
    );
    assert_eq!(view.observe(43), PidObservation::Zombie);
    assert_eq!(view.observe(44), PidObservation::Unknown);
    for pid in [0, 1, u32::MAX] {
        assert_eq!(view.observe(pid), PidObservation::Unknown, "{pid}");
    }
    // No such process can exist at i32::MAX, so the signal-less probe reports ESRCH.
    assert_eq!(view.observe(i32::MAX as u32), PidObservation::Absent);
}
