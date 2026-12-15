//! Bounded recognition of captured stderr lines.
use super::super::stderr_diagnostic::StderrScanner;
use hf_domain::usage_limit::USAGE_LIMIT_REASON;

fn quota_line() -> Vec<u8> {
    b"api_error: insufficient_quota".to_vec()
}

#[test]
fn recognizes_fragmented_and_final_partial_quota_lines_with_exact_offsets() {
    let line = quota_line();
    let mut scanner = StderrScanner::default();
    scanner.feed(0, b"prefix\n");
    scanner.feed(7, &line[..12]);
    scanner.feed(19, &line[12..]);
    scanner.finish((7 + line.len()) as u64);
    let diagnostic = scanner.diagnostic().expect("quota line");
    assert_eq!(diagnostic.start, 7);
    assert_eq!(diagnostic.end, (7 + line.len()) as u64);
    assert_eq!(diagnostic.diagnostic.reason, USAGE_LIMIT_REASON);

    let mut scanner = StderrScanner::default();
    scanner.feed(0, &line);
    scanner.finish(line.len() as u64);
    assert_eq!(scanner.diagnostic().unwrap().start, 0);
    assert_eq!(scanner.diagnostic().unwrap().end, line.len() as u64);
}

#[test]
fn discards_oversized_lines_and_refuses_offset_or_endpoint_mismatch() {
    let line = quota_line();
    let mut scanner = StderrScanner::default();
    scanner.feed(0, &vec![b'x'; 64 * 1024 + 1]);
    scanner.feed((64 * 1024 + 1) as u64, b"\n");
    scanner.feed((64 * 1024 + 2) as u64, &line);
    scanner.finish((64 * 1024 + 2 + line.len()) as u64);
    assert!(
        scanner.diagnostic().is_some(),
        "later bounded line is scanned"
    );

    let mut mismatch = StderrScanner::default();
    mismatch.feed(1, &line);
    mismatch.finish((line.len() + 1) as u64);
    assert!(mismatch.diagnostic().is_none());

    let mut bad_end = StderrScanner::default();
    bad_end.feed(0, &line);
    bad_end.finish(line.len() as u64 + 1);
    assert!(bad_end.diagnostic().is_none());
}
