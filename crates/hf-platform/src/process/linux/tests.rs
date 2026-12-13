//! Stat parsing, start encoding, boot ids and every verdict from synthetic evidence.
use super::{
    evidence::{Evidence, gather, identity_observation, identity_of, pid_observation},
    identity::{identity_in, observe_in},
    stat::{STAT_CAP, Stat, StatRead, encode_start, parse_stat, read_boot, read_stat},
    test_support::{BOOT, OTHER_BOOT, TempRoot, stat_line},
};
use hf_domain::{
    ctl::caller::PidObservation,
    process::{IdentityObservation, ProcessIdentity},
};
use nix::errno::Errno;

fn parsed(pid: u32, state: u8, start: u64) -> StatRead {
    StatRead::Parsed(Stat {
        pid,
        state,
        ppid: 1,
        starttime: start,
    })
}

fn evidence(stat: StatRead, probe: Option<Result<(), Errno>>) -> Evidence {
    Evidence {
        pid: 42,
        boot_before: Some(BOOT.into()),
        stat,
        probe,
        boot_after: Some(BOOT.into()),
    }
}

fn expected(start: u64) -> ProcessIdentity {
    let (seconds, micros) = encode_start(start);
    ProcessIdentity::new(42, seconds, micros, BOOT.into()).unwrap()
}

#[test]
fn parses_a_plain_stat_line() {
    let stat = parse_stat(&stat_line(42, "sleep", 'S', 7, 123_456), 42).unwrap();
    assert_eq!(
        stat,
        Stat {
            pid: 42,
            state: b'S',
            ppid: 7,
            starttime: 123_456
        }
    );
}

#[test]
fn comm_with_spaces_and_parentheses_ends_at_the_last_paren() {
    for comm in ["a b", "x) S 9 (y", "(((", "))", "a (b) c)"] {
        let stat = parse_stat(&stat_line(42, comm, 'R', 7, 99), 42).unwrap();
        assert_eq!(
            (stat.state, stat.ppid, stat.starttime),
            (b'R', 7, 99),
            "{comm}"
        );
    }
}

#[test]
fn non_utf8_comm_is_accepted() {
    let mut line = b"42 (".to_vec();
    line.extend([0xff, 0xfe, 0x80]);
    line.extend(b") S 7 ");
    line.extend("0 ".repeat(17).bytes());
    line.extend(b"55 1 2\n");
    assert_eq!(parse_stat(&line, 42).unwrap().starttime, 55);
}

#[test]
fn malformed_lines_are_refused() {
    let good = String::from_utf8(stat_line(42, "x", 'S', 7, 55)).unwrap();
    let cases: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"42".to_vec(),
        b"42 (x".to_vec(),
        b"42 () S 7 0".to_vec(),
        b"42 (x) S 7 0 0 0".to_vec(),
        good.replace(" 7 ", " seven ").into_bytes(),
        good.replace(" 55 ", " fifty ").into_bytes(),
        good.replace("(x) S", "(x) SS").into_bytes(),
        good.replace(" 7 ", " 4294967296 ").into_bytes(),
        good.replace(" 55 ", " 18446744073709551616 ").into_bytes(),
        good.replace(" 55 ", " -5 ").into_bytes(),
        good.replacen("42 (", "x42 (", 1).into_bytes(),
        good.replacen("42 (", "42(", 1).into_bytes(),
    ];
    for case in cases {
        assert_eq!(
            parse_stat(&case, 42),
            None,
            "{}",
            String::from_utf8_lossy(&case)
        );
    }
}

#[test]
fn pid_mismatch_is_refused() {
    assert_eq!(parse_stat(&stat_line(41, "x", 'S', 7, 55), 42), None);
}

#[test]
fn reading_a_stat_classifies_missing_malformed_and_oversized_files() {
    let root = TempRoot::new();
    root.write_stat(7, &stat_line(7, "ok", 'S', 1, 5));
    root.write_stat(8, b"garbage");
    root.write_stat(9, &vec![b'x'; STAT_CAP + 1]);
    assert!(matches!(read_stat(root.path(), 7), StatRead::Parsed(_)));
    let missing = read_stat(root.path(), 6);
    assert_eq!(missing, StatRead::Unreadable(Some(Errno::ENOENT as i32)));
    assert!(missing.is_gone());
    for pid in [8, 9] {
        assert_eq!(read_stat(root.path(), pid), StatRead::Unreadable(None));
    }
    assert!(!StatRead::Unreadable(None).is_gone());
    assert!(!StatRead::Unreadable(Some(Errno::EACCES as i32)).is_gone());
    assert!(StatRead::Unreadable(Some(Errno::EACCES as i32)).is_denied());
    assert!(StatRead::Unreadable(Some(Errno::EPERM as i32)).is_denied());
    for other in [Some(Errno::EISDIR as i32), Some(Errno::ENOENT as i32), None] {
        assert!(!StatRead::Unreadable(other).is_denied(), "{other:?}");
    }
    assert!(StatRead::Unreadable(Some(Errno::ESRCH as i32)).is_gone());
}

#[test]
fn start_encoding_is_injective_and_never_zero_seconds() {
    assert_eq!(encode_start(0), (1, 0));
    assert_eq!(encode_start(999_999), (1, 999_999));
    assert_eq!(encode_start(1_000_000), (2, 0));
    assert_eq!(encode_start(123_456_789), (124, 456_789));
    let (seconds, micros) = encode_start(u64::MAX);
    assert_eq!(seconds, 1 + u64::MAX / 1_000_000);
    assert!(micros < 1_000_000);
    let ticks = [0, 1, 999_999, 1_000_000, 1_000_001, 5_000_000, u64::MAX];
    for (i, a) in ticks.iter().enumerate() {
        assert_ne!(encode_start(*a).0, 0);
        for b in &ticks[i + 1..] {
            assert_ne!(encode_start(*a), encode_start(*b));
        }
    }
}

#[test]
fn boot_id_is_trimmed_and_validated_through_the_identity() {
    let root = TempRoot::new();
    assert_eq!(read_boot(root.path()), None);
    root.set_boot(BOOT);
    assert_eq!(read_boot(root.path()).as_deref(), Some(BOOT));
    root.add(42, 1, 'S', 5);
    assert_eq!(identity_in(root.path(), 42).unwrap().boot_uuid(), BOOT);
    root.set_boot(&BOOT.to_ascii_uppercase());
    assert_eq!(identity_in(root.path(), 42).unwrap().boot_uuid(), BOOT);
    for bad in [
        "not-a-uuid",
        "",
        "abcdef01-2345-6789-abcd-ef012345678",
        "zzzzzzzz-2345-6789-abcd-ef0123456789",
    ] {
        root.set_boot(bad);
        assert_eq!(identity_in(root.path(), 42), None, "{bad}");
    }
    std::fs::remove_file(root.path().join("sys/kernel/random/boot_id")).unwrap();
    assert_eq!(identity_in(root.path(), 42), None);
}

#[test]
fn live_and_zombie_states_have_an_identity_and_others_do_not() {
    for state in b"RSDTtWIPZ" {
        assert_eq!(
            identity_of(&evidence(parsed(42, *state, 77), None)),
            Some(expected(77)),
            "{}",
            *state as char
        );
    }
    for state in b"XxK?a" {
        assert_eq!(identity_of(&evidence(parsed(42, *state, 77), None)), None);
    }
    assert_eq!(identity_of(&evidence(parsed(41, b'S', 77), None)), None);
    assert_eq!(
        identity_of(&evidence(StatRead::Unreadable(None), None)),
        None
    );
}

#[test]
fn unstable_boot_evidence_voids_every_verdict() {
    let cases = [
        (Some(BOOT.to_owned()), Some(OTHER_BOOT.to_owned())),
        (None, Some(BOOT.to_owned())),
        (Some(BOOT.to_owned()), None),
        (None, None),
        (Some("malformed".into()), Some("malformed".into())),
    ];
    for (before, after) in cases {
        for stat in [
            parsed(42, b'S', 77),
            parsed(42, b'Z', 77),
            StatRead::Unreadable(Some(Errno::ESRCH as i32)),
        ] {
            let mut e = evidence(stat, Some(Err(Errno::ESRCH)));
            (e.boot_before, e.boot_after) = (before.clone(), after.clone());
            assert_eq!(identity_of(&e), None);
            assert_eq!(
                identity_observation(&expected(77), &e),
                IdentityObservation::Unknown
            );
            assert_eq!(pid_observation(&e), PidObservation::Unknown);
        }
    }
}

#[test]
fn boot_comparison_ignores_case() {
    let mut e = evidence(parsed(42, b'S', 77), None);
    e.boot_after = Some(BOOT.to_ascii_uppercase());
    assert_eq!(
        identity_observation(&expected(77), &e),
        IdentityObservation::Matching
    );
}

#[test]
fn identity_verdicts_for_present_processes() {
    let e = evidence(parsed(42, b'S', 77), None);
    assert_eq!(
        identity_observation(&expected(77), &e),
        IdentityObservation::Matching
    );
    assert_eq!(
        identity_observation(&expected(78), &e),
        IdentityObservation::Mismatch
    );
    let other_boot = ProcessIdentity::new(42, 1, 77, OTHER_BOOT.into()).unwrap();
    assert_eq!(
        identity_observation(&other_boot, &e),
        IdentityObservation::Mismatch
    );
    let zombie = evidence(parsed(42, b'Z', 77), None);
    assert_eq!(
        identity_observation(&expected(77), &zombie),
        IdentityObservation::Matching
    );
    let dead = evidence(parsed(42, b'X', 77), None);
    assert_eq!(
        identity_observation(&expected(77), &dead),
        IdentityObservation::Unknown
    );
}

#[test]
fn absence_needs_esrch_under_a_stable_boot() {
    let gone = || StatRead::Unreadable(Some(Errno::ENOENT as i32));
    let wanted = expected(77);
    assert_eq!(
        identity_observation(&wanted, &evidence(gone(), Some(Err(Errno::ESRCH)))),
        IdentityObservation::Dead
    );
    let undecided = [
        Some(Err(Errno::EPERM)),
        Some(Err(Errno::EINVAL)),
        Some(Ok(())),
        None,
    ];
    for probe in undecided {
        assert_eq!(
            identity_observation(&wanted, &evidence(gone(), probe)),
            IdentityObservation::Unknown
        );
        assert_eq!(
            pid_observation(&evidence(gone(), probe)),
            PidObservation::Unknown
        );
    }
    let denied = StatRead::Unreadable(Some(Errno::EACCES as i32));
    let e = evidence(denied, Some(Err(Errno::EPERM)));
    assert_eq!(
        identity_observation(&wanted, &e),
        IdentityObservation::Unknown
    );
    assert_eq!(pid_observation(&e), PidObservation::Unknown);
    assert_eq!(
        pid_observation(&evidence(gone(), Some(Err(Errno::ESRCH)))),
        PidObservation::Absent
    );
}

#[test]
fn pid_observation_covers_every_state_class() {
    assert_eq!(
        pid_observation(&evidence(parsed(42, b'R', 77), None)),
        PidObservation::Present(expected(77))
    );
    for state in b"RSDTtWIP" {
        assert!(matches!(
            pid_observation(&evidence(parsed(42, *state, 1), None)),
            PidObservation::Present(_)
        ));
    }
    assert_eq!(
        pid_observation(&evidence(parsed(42, b'Z', 77), None)),
        PidObservation::Zombie
    );
    for state in b"XxK?" {
        assert_eq!(
            pid_observation(&evidence(parsed(42, *state, 77), None)),
            PidObservation::Unknown
        );
    }
    assert_eq!(
        pid_observation(&evidence(parsed(41, b'S', 77), None)),
        PidObservation::Unknown
    );
}

#[test]
fn gather_probes_only_after_a_failed_read_and_bounds_the_pid() {
    let root = TempRoot::with_boot();
    root.add(42, 1, 'S', 5);
    let found = gather(root.path(), 42);
    assert_eq!(found.probe, None);
    assert_eq!(found.boot_before.as_deref(), Some(BOOT));
    assert_eq!(found.boot_after.as_deref(), Some(BOOT));
    let huge = gather(root.path(), u32::MAX);
    assert_eq!(huge.probe, Some(Err(Errno::EINVAL)));
    assert_eq!(pid_observation(&huge), PidObservation::Unknown);
}

#[test]
fn identity_and_observe_over_a_synthetic_root() {
    let root = TempRoot::with_boot();
    root.add(42, 1, 'S', 5_000_001);
    root.add(43, 1, 'Z', 9);
    root.add(1, 0, 'S', 1);
    let identity = identity_in(root.path(), 42).unwrap();
    assert_eq!(
        (identity.start_seconds(), identity.start_microseconds()),
        (6, 1)
    );
    assert_eq!(
        observe_in(root.path(), &identity),
        IdentityObservation::Matching
    );
    assert!(identity_in(root.path(), 43).is_some());
    assert_eq!(identity_in(root.path(), 1), None);
    assert_eq!(identity_in(root.path(), 0), None);
    assert_eq!(identity_in(root.path(), u32::MAX), None);
    root.add(42, 1, 'S', 5_000_002);
    assert_eq!(
        observe_in(root.path(), &identity),
        IdentityObservation::Mismatch
    );
    root.add(42, 1, 'S', 5_000_001);
    root.set_boot(OTHER_BOOT);
    assert_eq!(
        observe_in(root.path(), &identity),
        IdentityObservation::Mismatch
    );
    std::fs::remove_file(root.path().join("sys/kernel/random/boot_id")).unwrap();
    assert_eq!(
        observe_in(root.path(), &identity),
        IdentityObservation::Unknown
    );
}
