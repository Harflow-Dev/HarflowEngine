use super::audit;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn fixture(contents: &[u8]) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "hf-fdinfo-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&path, contents).unwrap();
    path
}

use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn fdinfo_flags_parser_accepts_bounded_kernel_records() {
    let path = fixture(
        b"pos:\t0\nflags:\t02000002\nmnt_id:\t1\nino:\t2\nlock:\t1: FLOCK ADVISORY WRITE 123 00:01:2 0 EOF\n",
    );
    assert_eq!(audit::flags(&path).unwrap(), 0o2000002);
    fs::remove_file(path).unwrap();
}

#[test]
fn fdinfo_flags_parser_refuses_missing_duplicate_malformed_and_unbounded_records() {
    let cases: &[&[u8]] = &[
        b"pos:\t0\n",
        b"flags:\t01\nflags:\t02\n",
        b"flags:\t8\n",
        b"flags:\t\n",
        b"flags:\t01",
        b"flags:\t01\n\xff",
    ];
    for contents in cases {
        let path = fixture(contents);
        assert!(
            audit::flags(&path).is_err(),
            "accepted malformed fdinfo {contents:?}"
        );
        fs::remove_file(path).unwrap();
    }
    let path = fixture(&vec![b'x'; 4097]);
    assert!(
        audit::flags(&path).is_err(),
        "accepted fdinfo over the byte bound"
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn spawn_audit_checks_deadline_before_procfs_access() {
    let executable = fs::File::open("/bin/true").unwrap();
    let error = audit::audit(&executable, Instant::now() - Duration::from_millis(1)).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[test]
fn procfs_witness_requires_matching_numeric_process_and_thread_links() {
    assert!(audit::thread_links_match(
        123,
        456,
        Path::new("123"),
        Path::new("123/task/456")
    ));
    assert!(!audit::thread_links_match(
        123,
        456,
        Path::new("124"),
        Path::new("123/task/456")
    ));
    assert!(!audit::thread_links_match(
        123,
        456,
        Path::new("123"),
        Path::new("123/task/457")
    ));
}

#[test]
fn non_proc_filesystem_fails_the_genuine_procfs_check() {
    let path = fixture(b"non-procfs fixture\n");
    let file = fs::File::open(&path).unwrap();
    assert!(audit::genuine(&file).is_err());
    fs::remove_file(path).unwrap();
}
