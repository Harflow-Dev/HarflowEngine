#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "run_real_watch/mod.rs"]
mod run_real_watch;
#[path = "run_real_process/mod.rs"]
mod support;

#[test]
fn ordinary_writer_watch_conformance_in_private_scratch() {
    let budget = run_real_watch::Budget::new();
    run_real_watch::roots::check(&budget);
    run_real_watch::terminal::check(&budget);
    run_real_watch::pressure::check(&budget);
    budget.check();
}
