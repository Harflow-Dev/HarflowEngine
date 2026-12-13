//! Shared bounds of the explicit run environment, measured on lengths only.
//!
//! An entry is the `KEY=value\0` string the kernel receives. The total is counted as the
//! kernel counts it: each entry's string plus one pointer. Callers pass byte lengths, so this
//! module needs no OS string type.

pub const MAX_ENVIRONMENT_ENTRIES: usize = 4096;
pub const MAX_ENVIRONMENT_KEY_BYTES: usize = 4096;
/// Bound of one `KEY=value\0` string (Linux `MAX_ARG_STRLEN`).
pub const MAX_ENVIRONMENT_RECORD_BYTES: usize = 131_072;
pub const MAX_ENVIRONMENT_BYTES: usize = 786_432;
/// Fixed prefix of the HFTE encoding: magic, version and the u64 entry count.
pub const ENVIRONMENT_ENCODING_PREFIX_BYTES: usize = 13;
/// Largest HFTE encoding the bounds admit. An entry encodes in `key + value + 8` bytes and
/// is counted as `key + value + 10`, so the encoding never exceeds the prefix plus the total.
pub const MAX_ENVIRONMENT_ENCODED_BYTES: usize =
    ENVIRONMENT_ENCODING_PREFIX_BYTES + MAX_ENVIRONMENT_BYTES;
const SEPARATOR_AND_NUL_BYTES: usize = 2;
const POINTER_BYTES: usize = 8;

/// The bound an environment exceeds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnvironmentBound {
    Entries,
    Key,
    Record,
    Total,
}

/// Checks `(key length, value length)` pairs against every bound with checked arithmetic.
pub fn environment_fits(
    entries: impl IntoIterator<Item = (usize, usize)>,
) -> Result<(), EnvironmentBound> {
    let mut count = 0_usize;
    let mut total = 0_usize;
    for (key, value) in entries {
        count += 1;
        if count > MAX_ENVIRONMENT_ENTRIES {
            return Err(EnvironmentBound::Entries);
        }
        if key > MAX_ENVIRONMENT_KEY_BYTES {
            return Err(EnvironmentBound::Key);
        }
        let record = key
            .checked_add(value)
            .and_then(|n| n.checked_add(SEPARATOR_AND_NUL_BYTES))
            .filter(|n| *n <= MAX_ENVIRONMENT_RECORD_BYTES)
            .ok_or(EnvironmentBound::Record)?;
        total = record
            .checked_add(POINTER_BYTES)
            .and_then(|n| n.checked_add(total))
            .filter(|n| *n <= MAX_ENVIRONMENT_BYTES)
            .ok_or(EnvironmentBound::Total)?;
    }
    Ok(())
}
