//! The file writes `harflow-setup` makes: exclusive backup copies and atomic replacement of a
//! config. Every one is checked against the test-only confinement root first, and failures carry
//! Python's `OSError` text.
use super::{
    confine,
    errors::{os_error_text, os_error_with},
};
use hf_application::setup::port::CopyOutcome;
use hf_domain::ctl::text::py_repr;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, renameat},
    sys::stat::{Mode, SFlag, fchmod, fstatat},
    unistd::{UnlinkatFlags, unlinkat},
};
use std::{
    ffi::OsString,
    fs::{self, File, FileTimes},
    io::Write,
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// A directory opened once. Every later create, stat, rename and unlink is relative to this handle,
/// so retargeting a symlink in the path afterwards changes nothing.
struct Parent {
    handle: OwnedFd,
    name: String,
}

fn directory_path(handle: &OwnedFd) -> Result<std::path::PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        let mut path = std::path::PathBuf::new();
        nix::fcntl::fcntl(handle, nix::fcntl::FcntlArg::F_GETPATH(&mut path))
            .map_err(|error| format!("cannot resolve the directory handle: {error}"))?;
        Ok(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", handle.as_raw_fd()))
            .map_err(|error| format!("cannot resolve the directory handle: {error}"))
    }
}

fn checked(root: Option<&OsString>, handle: OwnedFd, shown: &str) -> Result<OwnedFd, String> {
    if root.is_some() {
        confine::check_directory(root, &directory_path(&handle)?, shown)?;
    }
    Ok(handle)
}

/// The directory a relative path's empty parent stands for.
fn dot(dir: &str) -> &str {
    if dir.is_empty() { "." } else { dir }
}

fn io_text(errno: Errno, path: &str) -> String {
    os_error_text(&std::io::Error::from(errno), path)
}

const DIRECTORY: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_CLOEXEC);

/// The text for a directory that was just made (or already named) and could not be re-opened.
/// `ENOTDIR` and `ELOOP` mean the name is a non-directory (a file, or a dangling link) where a
/// directory was wanted; Python's `Path.mkdir(exist_ok=True)` raises `FileExistsError`
/// (`[Errno 17] File exists`) for exactly that, so it is reproduced. Every other errno is kept.
fn reopen_error(errno: Errno, path: &str) -> String {
    match errno {
        Errno::ENOTDIR | Errno::ELOOP => io_text(Errno::EEXIST, path),
        other => io_text(other, path),
    }
}

/// `Path.mkdir(parents=True, exist_ok=True)` as handle operations: the deepest existing ancestor
/// is opened and checked against the confinement root; each missing component is made with
/// `mkdirat` and re-opened with `O_NOFOLLOW` through its parent's handle and checked again before
/// descending. Errors name the directory that could not be made, as Python's do. `create` false
/// only opens. `between` runs after every check and before the next effect.
fn open_dir(
    root: Option<&OsString>,
    path: &str,
    create: bool,
    between: &dyn Fn(),
) -> Result<OwnedFd, String> {
    match nix::fcntl::open(path, DIRECTORY, Mode::empty()) {
        Ok(handle) => {
            let handle = checked(root, handle, path)?;
            between();
            Ok(handle)
        }
        Err(Errno::ENOENT) if create => {
            let (Some(up), Some(name)) = (
                Path::new(path).parent().and_then(Path::to_str),
                Path::new(path).file_name().and_then(|name| name.to_str()),
            ) else {
                return Err(io_text(Errno::ENOENT, path));
            };
            let parent = open_dir(root, dot(up), true, between)?;
            let made = nix::sys::stat::mkdirat(&parent, name, Mode::from_bits_truncate(0o777));
            if let Err(errno) = made
                && errno != Errno::EEXIST
            {
                return Err(io_text(errno, path));
            }
            let flags = DIRECTORY | OFlag::O_NOFOLLOW;
            let handle = nix::fcntl::openat(&parent, name, flags, Mode::empty())
                .map_err(|errno| reopen_error(errno, path))?;
            let handle = checked(root, handle, path)?;
            between();
            Ok(handle)
        }
        // The path exists but is not a directory: Python's `mkdir` says it exists.
        Err(Errno::ENOTDIR) if fs::symlink_metadata(path).is_ok() => {
            Err(io_text(Errno::EEXIST, path))
        }
        Err(errno) => Err(io_text(errno, path)),
    }
}

/// `Path.mkdir(parents=True, exist_ok=True)`: the default mode under the process umask.
pub fn mkdir_p(path: &str) -> Result<(), String> {
    open_dir(std::env::var_os(confine::ENV).as_ref(), path, true, &|| {}).map(drop)
}

/// The parent of `path`, opened (and with `create`, made) through checked handles.
fn open_parent(
    root: Option<&OsString>,
    path: &str,
    create: bool,
    between: &dyn Fn(),
) -> Result<Parent, String> {
    let target = Path::new(path);
    let (Some(dir), Some(name)) = (
        target.parent().and_then(Path::to_str),
        target.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err(format!("cannot write to {path}"));
    };
    let handle = open_dir(root, dot(dir), create, between)?;
    Ok(Parent {
        handle,
        name: name.to_owned(),
    })
}

fn create_at(parent: &Parent, name: &str, mode: Mode) -> Result<File, Errno> {
    let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_CLOEXEC;
    nix::fcntl::openat(&parent.handle, name, flags, mode).map(File::from)
}

/// `back_up`'s copy: exclusive creation, the bytes, then `copystat` (times and mode bits). A
/// failure after creation removes the partial file, so a failed copy leaves nothing behind.
pub fn copy_exclusive(from: &str, to: &str) -> CopyOutcome {
    copy_exclusive_with(std::env::var_os(confine::ENV).as_ref(), from, to, &|| {})
}

fn copy_exclusive_with(
    root: Option<&OsString>,
    from: &str,
    to: &str,
    between: &dyn Fn(),
) -> CopyOutcome {
    let parent = match open_parent(root, to, false, between) {
        Ok(parent) => parent,
        Err(text) => return CopyOutcome::Failed(text),
    };
    let bytes = match fs::read(from) {
        Ok(bytes) => bytes,
        Err(error) => return CopyOutcome::Failed(os_error_text(&error, from)),
    };
    // Created owner-only so the copy is never more readable than its source while it is being written;
    // `fill_backup` applies the source's mode bits once the contents are in place.
    let mut target = match create_at(&parent, &parent.name, Mode::from_bits_truncate(0o600)) {
        Ok(file) => file,
        Err(Errno::EEXIST) => return CopyOutcome::Exists,
        Err(errno) => {
            return CopyOutcome::Failed(os_error_text(&std::io::Error::from(errno), to));
        }
    };
    match fill_backup(&mut target, from, &bytes) {
        Ok(()) => CopyOutcome::Done,
        Err(error) => {
            let _ = unlinkat(
                &parent.handle,
                parent.name.as_str(),
                UnlinkatFlags::NoRemoveDir,
            );
            CopyOutcome::Failed(os_error_text(&error, to))
        }
    }
}

fn fill_backup(target: &mut File, from: &str, bytes: &[u8]) -> std::io::Result<()> {
    target.write_all(bytes)?;
    let meta = fs::metadata(from)?;
    target.set_times(
        FileTimes::new()
            .set_accessed(meta.accessed()?)
            .set_modified(meta.modified()?),
    )?;
    target.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o7777))
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";

/// Eight characters of the alphabet `tempfile` uses, from the clock, process and a counter.
fn random_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut state = (nanos as u64)
        ^ u64::from(std::process::id()).rotate_left(32)
        ^ SEQUENCE
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut out = String::new();
    for _ in 0..8 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(char::from(
            ALPHABET[(state % ALPHABET.len() as u64) as usize],
        ));
    }
    out
}

/// A new `0600` file `.<name>.<suffix>` beside the target, created exclusively through the handle.
fn create_temp(parent: &Parent, dir: &str) -> Result<(File, String), String> {
    for _ in 0..100 {
        let temp = format!(".{}.{}", parent.name, random_suffix());
        match create_at(parent, &temp, Mode::from_bits_truncate(0o600)) {
            Ok(file) => return Ok((file, temp)),
            Err(Errno::EEXIST) => {}
            Err(errno) => {
                let shown = format!("{dir}/{temp}");
                return Err(os_error_text(&std::io::Error::from(errno), &shown));
            }
        }
    }
    Err("No usable temporary file name found".to_owned())
}

/// The permission bits of an existing target, read relative to the pinned parent; `None` when it
/// does not exist. A target that is a symlink is refused: the caller resolved links already, so a
/// link here was swapped in after the check, and its own mode is not the file's.
fn original_mode(parent: &Parent, path: &str) -> Result<Option<Mode>, String> {
    let flags = AtFlags::AT_SYMLINK_NOFOLLOW;
    match fstatat(&parent.handle, parent.name.as_str(), flags) {
        Ok(stat) if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT == SFlag::S_IFLNK => {
            Err(io_text(Errno::ELOOP, path))
        }
        Ok(stat) => Ok(Some(
            Mode::from_bits_truncate(stat.st_mode) & Mode::from_bits_truncate(0o777),
        )),
        Err(Errno::ENOENT) => Ok(None),
        Err(errno) => Err(io_text(errno, path)),
    }
}

fn fill_temp(file: &File, bytes: &[u8], mode: Option<Mode>) -> Result<(), String> {
    let raw = |error: std::io::Error| {
        let text = os_error_with(&error, "");
        text.strip_suffix(": ").map_or(text.clone(), str::to_owned)
    };
    let mut writer = file;
    writer.write_all(bytes).map_err(raw)?;
    file.sync_all().map_err(raw)?;
    if let Some(mode) = mode {
        fchmod(file, mode).map_err(|errno| raw(std::io::Error::from(errno)))?;
    }
    Ok(())
}

/// `write_config`'s replacement: a temp file beside the target, written and synced, given the old
/// mode, then renamed over it, all relative to one directory handle. The temp file is removed on
/// any failure; there is no copy fallback across file systems.
pub fn write_atomic(path: &str, bytes: &[u8]) -> Result<(), String> {
    write_atomic_with(std::env::var_os(confine::ENV).as_ref(), path, bytes, &|| {})
}

fn write_atomic_with(
    root: Option<&OsString>,
    path: &str,
    bytes: &[u8],
    between: &dyn Fn(),
) -> Result<(), String> {
    let target = Path::new(path);
    let Some(dir) = target.parent().and_then(Path::to_str) else {
        return Err(format!("cannot write to {path}"));
    };
    let parent = open_parent(root, path, true, between)?;
    let mode = original_mode(&parent, path)?;
    let (file, temp) = create_temp(&parent, dir)?;
    let finished = fill_temp(&file, bytes, mode).and_then(|()| {
        let handle = &parent.handle;
        renameat(handle, temp.as_str(), handle, parent.name.as_str()).map_err(|errno| {
            let shown = format!("{} -> {}", py_repr(&format!("{dir}/{temp}")), py_repr(path));
            os_error_with(&std::io::Error::from(errno), &shown)
        })
    });
    if finished.is_err() {
        let _ = unlinkat(&parent.handle, temp.as_str(), UnlinkatFlags::NoRemoveDir);
    }
    finished
}

#[cfg(test)]
#[path = "writes_tests.rs"]
mod tests;
