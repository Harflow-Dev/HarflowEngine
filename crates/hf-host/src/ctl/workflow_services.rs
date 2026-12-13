//! The workflow definition services of `harflow-ctl`: the definition input and, where the
//! store-backed paths exist, the catalog operations.
use std::io::Read;

const MAX_INPUT: u64 = 1 << 20;

/// `[Errno N] strerror: 'path'`, as Python reports a file it cannot read.
fn os_message(source: &str, error: &std::io::Error) -> String {
    let text = error.to_string();
    let reason = text.split(" (os error").next().unwrap_or(&text);
    match error.raw_os_error() {
        Some(number) => format!(
            "[Errno {number}] {reason}: {}",
            hf_domain::ctl::text::py_repr(source)
        ),
        None => text,
    }
}

/// The definition text, at most 1 MiB (one more byte is read to tell).
pub(super) fn input(source: &str) -> Result<String, String> {
    let mut bytes = Vec::new();
    let read = if source == "-" {
        std::io::stdin()
            .lock()
            .take(MAX_INPUT + 1)
            .read_to_end(&mut bytes)
    } else {
        std::fs::File::open(source)
            .and_then(|file| file.take(MAX_INPUT + 1).read_to_end(&mut bytes))
    };
    read.map_err(|error| os_message(source, &error))?;
    if u64::try_from(bytes.len()).is_ok_and(|length| length > MAX_INPUT) {
        return Err("Workflow definition is larger than 1048576 bytes".to_string());
    }
    String::from_utf8(bytes).map_err(|error| utf8_message(error.as_bytes(), &error.utf8_error()))
}

/// Python's `UnicodeDecodeError` text for the same bytes.
fn utf8_message(bytes: &[u8], error: &std::str::Utf8Error) -> String {
    let start = error.valid_up_to();
    let (end, reason) = match error.error_len() {
        Some(length) => {
            let first = bytes[start];
            let reason = if (0xC2..=0xF4).contains(&first) {
                "invalid continuation byte"
            } else {
                "invalid start byte"
            };
            (start + length, reason)
        }
        None => (bytes.len(), "unexpected end of data"),
    };
    if end - start == 1 {
        format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
            bytes[start]
        )
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
            end - 1
        )
    }
}

// Reads serve where the store reads do; saving and deleting need the task runtime (macOS arm64).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) use super::workflow_store_host::{delete, save};
#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
pub(super) use super::workflow_store_host::{get, list, validate};
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub(super) use super::workflow_store_other::{delete, save};
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) use super::workflow_store_other::{get, list, validate};
