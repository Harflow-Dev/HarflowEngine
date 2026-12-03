#![forbid(unsafe_code)]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "d16_process/inventory.rs"]
mod inventory;
#[path = "d16_process/policy.rs"]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod policy;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "d16_process/prereap_tests.rs"]
mod prereap_tests;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "d16_process/server.rs"]
mod server;

/// Built with ordinary libtest; invoke only this exact ignored test with nocapture.
#[test]
#[ignore = "private bounded D16 custody protocol"]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn d16_observer_server() {
    assert!(server::run().is_ok());
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "d16_process/wire.rs"]
mod wire;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "d16_process/prereap.rs"]
mod prereap;
