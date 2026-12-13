#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The shared run-environment bounds, measured on lengths only.
use hf_domain::environment::{
    ENVIRONMENT_ENCODING_PREFIX_BYTES, EnvironmentBound, MAX_ENVIRONMENT_BYTES,
    MAX_ENVIRONMENT_ENCODED_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_ENVIRONMENT_KEY_BYTES,
    MAX_ENVIRONMENT_RECORD_BYTES, environment_fits,
};

/// Bytes the kernel adds to each entry: `=`, NUL and the pointer.
const OVERHEAD: usize = 2 + 8;

fn fits(entries: &[(usize, usize)]) -> Result<(), EnvironmentBound> {
    environment_fits(entries.iter().copied())
}

#[test]
fn constants_match_the_approved_bounds() {
    assert_eq!(MAX_ENVIRONMENT_ENTRIES, 4096);
    assert_eq!(MAX_ENVIRONMENT_KEY_BYTES, 4096);
    assert_eq!(MAX_ENVIRONMENT_RECORD_BYTES, 131_072);
    assert_eq!(MAX_ENVIRONMENT_BYTES, 786_432);
    assert_eq!(ENVIRONMENT_ENCODING_PREFIX_BYTES, 13);
    assert_eq!(
        MAX_ENVIRONMENT_ENCODED_BYTES,
        ENVIRONMENT_ENCODING_PREFIX_BYTES + MAX_ENVIRONMENT_BYTES
    );
    const { assert!(MAX_ENVIRONMENT_ENCODED_BYTES <= 4 * 1024 * 1024) };
}

#[test]
fn empty_environment_and_typical_shell_fit() {
    assert_eq!(fits(&[]), Ok(()));
    assert_eq!(fits(&[(4, 20); 300]), Ok(()));
    assert_eq!(fits(&[(0, 0)]), Ok(()), "key shape is not a length bound");
}

#[test]
fn entry_count_boundary() {
    assert_eq!(fits(&vec![(1, 0); MAX_ENVIRONMENT_ENTRIES]), Ok(()));
    assert_eq!(
        fits(&vec![(1, 0); MAX_ENVIRONMENT_ENTRIES + 1]),
        Err(EnvironmentBound::Entries)
    );
}

#[test]
fn count_is_refused_before_a_lazy_iterator_is_exhausted() {
    let mut pulled = 0_usize;
    let endless = std::iter::repeat_with(|| {
        pulled += 1;
        (1, 0)
    });
    assert_eq!(environment_fits(endless), Err(EnvironmentBound::Entries));
    assert_eq!(pulled, MAX_ENVIRONMENT_ENTRIES + 1);
}

#[test]
fn record_boundary_with_a_one_byte_key() {
    let value = MAX_ENVIRONMENT_RECORD_BYTES - 2 - 1;
    assert_eq!(value, 131_069);
    assert_eq!(fits(&[(1, value)]), Ok(()));
    assert_eq!(fits(&[(1, value + 1)]), Err(EnvironmentBound::Record));
}

#[test]
fn record_boundary_with_the_longest_key() {
    let key = MAX_ENVIRONMENT_KEY_BYTES;
    let value = MAX_ENVIRONMENT_RECORD_BYTES - 2 - key;
    assert_eq!(fits(&[(key, value)]), Ok(()));
    assert_eq!(fits(&[(key, value + 1)]), Err(EnvironmentBound::Record));
}

#[test]
fn key_boundary() {
    assert_eq!(fits(&[(MAX_ENVIRONMENT_KEY_BYTES, 0)]), Ok(()));
    assert_eq!(
        fits(&[(MAX_ENVIRONMENT_KEY_BYTES + 1, 0)]),
        Err(EnvironmentBound::Key)
    );
}

#[test]
fn total_boundary_counts_separator_nul_and_pointer() {
    // Six records of 131,064 bytes plus the pointer fill the budget exactly.
    let value = (MAX_ENVIRONMENT_BYTES / 6) - OVERHEAD - 1;
    assert_eq!(6 * (1 + value + OVERHEAD), MAX_ENVIRONMENT_BYTES);
    let exact = [(1, value); 6];
    assert_eq!(fits(&exact), Ok(()));
    let mut over = exact;
    over[5].1 += 1;
    assert_eq!(fits(&over), Err(EnvironmentBound::Total));
    let mut extra = exact.to_vec();
    extra.push((0, 0));
    assert_eq!(fits(&extra), Err(EnvironmentBound::Total));
}

#[test]
fn many_small_entries_are_bounded_by_the_total() {
    // 4096 entries of 192 bytes each is 786,432 counted bytes; one more byte is over.
    let value = 192 - 1 - OVERHEAD;
    assert_eq!(MAX_ENVIRONMENT_ENTRIES * 192, MAX_ENVIRONMENT_BYTES);
    let mut entries = vec![(1, value); MAX_ENVIRONMENT_ENTRIES];
    assert_eq!(fits(&entries), Ok(()));
    entries[0].1 += 1;
    assert_eq!(fits(&entries), Err(EnvironmentBound::Total));
}

#[test]
fn hostile_lengths_do_not_overflow() {
    assert_eq!(fits(&[(usize::MAX, 0)]), Err(EnvironmentBound::Key));
    assert_eq!(fits(&[(1, usize::MAX)]), Err(EnvironmentBound::Record));
    assert_eq!(fits(&[(0, usize::MAX)]), Err(EnvironmentBound::Record));
    assert_eq!(
        fits(&[(MAX_ENVIRONMENT_KEY_BYTES, usize::MAX - 1)]),
        Err(EnvironmentBound::Record)
    );
    assert_eq!(
        fits(&[(1, usize::MAX - 2), (1, 1)]),
        Err(EnvironmentBound::Record)
    );
}

#[test]
fn first_failing_entry_decides_the_reported_bound() {
    assert_eq!(
        fits(&[(1, 1), (MAX_ENVIRONMENT_KEY_BYTES + 1, 0), (1, usize::MAX)]),
        Err(EnvironmentBound::Key)
    );
    assert_eq!(
        fits(&[(1, 1), (1, MAX_ENVIRONMENT_RECORD_BYTES), (1, 1)]),
        Err(EnvironmentBound::Record)
    );
}
