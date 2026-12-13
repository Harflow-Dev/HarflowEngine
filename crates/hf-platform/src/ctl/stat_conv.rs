//! Conversions of raw `stat` fields that differ in width between Unix targets.
//!
//! `mode_t` is `u16` on macOS and `u32` on Linux; `dev_t` is `i32` on macOS and `u64` on
//! Linux. The helpers give one lint-clean spelling of each conversion for both targets.
use nix::libc;

/// The mode bits as a `u32`.
#[cfg(target_os = "linux")]
pub(crate) fn mode_bits(mode: libc::mode_t) -> u32 {
    mode
}

/// The mode bits as a `u32`.
#[cfg(not(target_os = "linux"))]
pub(crate) fn mode_bits(mode: libc::mode_t) -> u32 {
    u32::from(mode)
}

/// A device number as the signed identity the inventory and tokens record. A narrow signed
/// device (macOS) sign-extends, as it always has; a wide unsigned one (Linux) keeps its bits.
pub(crate) fn dev_i64(dev: libc::dev_t) -> i64 {
    dev as i64
}

/// A device number as the unsigned identity `std::os::unix::fs::MetadataExt::dev` reports.
#[cfg(target_os = "linux")]
pub(crate) fn dev_u64(dev: libc::dev_t) -> u64 {
    dev
}

/// A device number as the unsigned identity `std::os::unix::fs::MetadataExt::dev` reports.
#[cfg(not(target_os = "linux"))]
pub(crate) fn dev_u64(dev: libc::dev_t) -> u64 {
    dev as u64
}

/// A block count from `statvfs` (`fsblkcnt_t`: `u32` on macOS, `u64` on Linux) as a `u64`.
#[cfg(target_os = "linux")]
pub(crate) fn block_count(blocks: libc::fsblkcnt_t) -> u64 {
    blocks
}

/// A block count from `statvfs` (`fsblkcnt_t`: `u32` on macOS, `u64` on Linux) as a `u64`.
#[cfg(not(target_os = "linux"))]
pub(crate) fn block_count(blocks: libc::fsblkcnt_t) -> u64 {
    u64::from(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_bits_keeps_the_type_and_permission_bits() {
        let mode: libc::mode_t = libc::S_IFREG | 0o640;
        assert_eq!(mode_bits(mode), 0o100_640_u32);
        assert_eq!(mode_bits(libc::S_IFMT), 0o170_000);
        assert_eq!(
            mode_bits(mode) & mode_bits(libc::S_IFMT),
            mode_bits(libc::S_IFREG)
        );
    }

    #[test]
    fn block_counts_convert_without_loss() {
        let blocks: libc::fsblkcnt_t = 4096;
        assert_eq!(block_count(blocks), 4096);
        assert_eq!(
            block_count(libc::fsblkcnt_t::from(u16::MAX)),
            u64::from(u16::MAX)
        );
    }

    #[test]
    fn small_device_numbers_convert_alike() {
        let dev: libc::dev_t = 0x1234;
        assert_eq!(dev_i64(dev), 0x1234);
        assert_eq!(dev_u64(dev), 0x1234);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn narrow_signed_device_sign_extends() {
        let dev: libc::dev_t = -5;
        assert_eq!(dev_i64(dev), -5);
        assert_eq!(dev_u64(dev), (-5_i64) as u64);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wide_device_above_i32_max_keeps_its_bits() {
        let dev: libc::dev_t = u64::from(u32::MAX) + 7;
        assert_eq!(dev_i64(dev), i64::from(u32::MAX) + 7);
        assert_eq!(dev_u64(dev), u64::from(u32::MAX) + 7);
        let top: libc::dev_t = u64::MAX;
        assert_eq!(dev_i64(top), -1);
        assert_eq!(dev_u64(top), u64::MAX);
    }
}
