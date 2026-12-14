use super::{normalize, refusal};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
fn open(path: &Path, directory: bool) -> io::Result<File> {
    if fs::canonicalize(path)? != path {
        return Err(refusal("pin-canonical-path"));
    }
    let flags = nix::libc::O_NOFOLLOW
        | nix::libc::O_CLOEXEC
        | nix::libc::O_NONBLOCK
        | if directory { nix::libc::O_DIRECTORY } else { 0 };
    let file = normalize(
        OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)?
            .into(),
    )?;
    let held = file.metadata()?;
    let observed = fs::symlink_metadata(path)?;
    if held.dev() != observed.dev() || held.ino() != observed.ino() || (directory && !held.is_dir())
    {
        return Err(refusal("pin-observed-identity-or-directory"));
    }
    Ok(file)
}
pub(super) fn executable(path: &Path) -> io::Result<File> {
    let file = open(path, false)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(refusal("pin-executable-type-or-mode"));
    }
    let mut magic = [0; 20];
    (&file).read_exact(&mut magic)?;
    let machine = if cfg!(target_arch = "x86_64") {
        62
    } else if cfg!(target_arch = "aarch64") {
        183
    } else {
        0
    };
    if magic[..4] != *b"\x7fELF"
        || magic[4] != 2
        || magic[5] != 1
        || magic[6] != 1
        || !matches!(u16::from_le_bytes([magic[16], magic[17]]), 2 | 3)
        || machine == 0
        || u16::from_le_bytes([magic[18], magic[19]]) != machine
    {
        return Err(refusal("pin-native-elf-header"));
    }
    Ok(file)
}
pub(super) fn directory(path: &Path) -> io::Result<File> {
    open(path, true)
}
