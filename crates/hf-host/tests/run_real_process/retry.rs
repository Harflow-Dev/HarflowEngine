//! Bounded retry of a store read that can race the detached owner holding the store.

use std::time::{Duration, Instant};

/// Retries only `Busy` (the detached owner can still hold the store) with a short backoff.
/// One cutoff is fixed before the first attempt; no attempt or storage call starts or runs
/// past it, and once it has passed the last original error fails the test.
pub fn retry_busy<T>(mut attempt: impl FnMut(Instant) -> hf_storage::Result<T>) -> T {
    let cutoff = Instant::now() + Duration::from_secs(5);
    loop {
        match attempt(cutoff) {
            Ok(value) => return value,
            Err(hf_storage::Error::Busy) if Instant::now() < cutoff => {
                std::thread::sleep(Duration::from_millis(40));
                // The sleep may cross the cutoff: no attempt starts after it.
                assert!(
                    Instant::now() < cutoff,
                    "store read failed: {:?}",
                    hf_storage::Error::Busy
                );
            }
            Err(error) => panic!("store read failed: {error:?}"),
        }
    }
}
