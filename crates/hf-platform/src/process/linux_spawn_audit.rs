//! Fail-closed evidence audit; closefrom independently enforces child inheritance.
use super::refusal;
use nix::sys::statfs::{PROC_SUPER_MAGIC, fstatfs};
use std::{
    collections::BTreeSet,
    ffi::CString,
    fs::{self, File},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
    time::Instant,
};
fn fd_refusal(category: &'static str, fd: i32) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Linux spawn qualification refused: {category}; fd={fd}"),
    )
}
const MAX_FDS: usize = 4096;
fn listing(directory: &mut rustix::fs::Dir, deadline: Instant) -> io::Result<BTreeSet<i32>> {
    let mut result = BTreeSet::new();
    directory.rewind();
    for entry in directory.by_ref() {
        check_deadline(deadline)?;
        let entry = entry?;
        let text = entry
            .file_name()
            .to_str()
            .map_err(|_| refusal("inventory-name-encoding"))?;
        if text == "." || text == ".." {
            continue;
        }
        if result.len() >= MAX_FDS {
            return Err(refusal("inventory-count-bound"));
        }
        let number: i32 = text.parse().map_err(|_| refusal("inventory-name-number"))?;
        if number < 0 || number.to_string() != text {
            return Err(refusal("inventory-name-canonical-number"));
        }
        result.insert(number);
    }
    Ok(result)
}
fn beneath(directory: &File, path: &Path, is_directory: bool) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    if is_directory {
        flags |= OFlags::DIRECTORY;
    }
    Ok(File::from(openat2(
        directory,
        path,
        flags,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS,
    )?))
}
fn evidence(directory: &File, fd: i32) -> io::Result<(u64, u64, u64)> {
    let mut text = String::new();
    let file = beneath(directory, Path::new(&fd.to_string()), false)?;
    genuine(&file)?;
    let metadata = file.metadata()?;
    file.take(4097).read_to_string(&mut text)?;
    Ok((parse_flags(&text)?, metadata.dev(), metadata.ino()))
}
fn parse_flags(text: &str) -> io::Result<u64> {
    if text.len() > 4096 {
        return Err(refusal("fdinfo-size-bound"));
    }
    let mut values = text.lines().filter(|line| line.starts_with("flags:"));
    let raw = values
        .next()
        .and_then(|line| line.strip_prefix("flags:\t"))
        .ok_or_else(|| refusal("fdinfo-flags-field"))?;
    if raw.is_empty() || !raw.bytes().all(|v| (b'0'..=b'7').contains(&v)) || values.next().is_some()
    {
        return Err(refusal("fdinfo-flags-malformed-or-duplicate"));
    }
    let flags = u64::from_str_radix(raw, 8).map_err(|_| refusal("fdinfo-flags-overflow"))?;
    if !text.ends_with('\n') || !text.is_ascii() {
        return Err(refusal("fdinfo-text-format"));
    }
    Ok(flags)
}
#[cfg(test)]
pub(super) fn flags(path: &Path) -> io::Result<u64> {
    let mut text = String::new();
    File::open(path)?.take(4097).read_to_string(&mut text)?;
    parse_flags(&text)
}
pub(super) fn genuine(file: &File) -> io::Result<()> {
    if fstatfs(file)?.filesystem_type() != PROC_SUPER_MAGIC {
        return Err(refusal("procfs-filesystem-type"));
    }
    Ok(())
}
fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "spawn audit deadline",
        ));
    }
    Ok(())
}
pub(super) fn thread_links_match(tgid: i32, tid: i32, process: &Path, thread: &Path) -> bool {
    thread == Path::new(&format!("{tgid}/task/{tid}")) && process == Path::new(&tgid.to_string())
}
fn witness(directory: &File, fdinfo: &File, tgid: i32, tid: i32) -> io::Result<()> {
    let thread = fs::read_link("/proc/thread-self")?;
    if !thread_links_match(tgid, tid, &fs::read_link("/proc/self")?, &thread) {
        return Err(refusal("proc-self-thread-link-witness"));
    }
    for name in ["fd", "fdinfo"] {
        let witness = File::open(std::path::Path::new("/proc/thread-self").join(name))?;
        genuine(&witness)?;
        let numeric = if name == "fd" {
            directory.metadata()?
        } else {
            fdinfo.metadata()?
        };
        let actual = witness.metadata()?;
        if numeric.dev() != actual.dev() || numeric.ino() != actual.ino() {
            return Err(refusal("proc-thread-directory-witness"));
        }
    }
    Ok(())
}
pub(super) fn audit(executable: &File, deadline: Instant) -> io::Result<CString> {
    check_deadline(deadline)?;
    let tgid = nix::unistd::getpid().as_raw();
    let tid = nix::unistd::gettid().as_raw();
    let base = std::path::PathBuf::from(format!("/proc/{tgid}/task/{tid}"));
    let proc_root = File::open("/proc")?;
    genuine(&proc_root)?;
    let relative = std::path::PathBuf::from(format!("{tgid}/task/{tid}"));
    let directory = beneath(&proc_root, &relative.join("fd"), true)?;
    let fdinfo = beneath(&proc_root, &relative.join("fdinfo"), true)?;
    genuine(&directory)?;
    genuine(&fdinfo)?;
    witness(&directory, &fdinfo, tgid, tid)?;
    let metadata = directory.metadata()?;
    let observed = fs::metadata(base.join("fd"))?;
    if metadata.dev() != observed.dev() || metadata.ino() != observed.ino() {
        return Err(refusal("proc-fd-directory-observed-identity"));
    }
    let pinned = base.join("fd").join(directory.as_raw_fd().to_string());
    let root = pinned.as_path();
    let mut entries = rustix::fs::Dir::read_from(&directory)?;
    let info_held = fdinfo.metadata()?;
    let info_observed = fs::metadata(base.join("fdinfo"))?;
    if info_held.dev() != info_observed.dev() || info_held.ino() != info_observed.ino() {
        return Err(refusal("proc-fdinfo-directory-observed-identity"));
    }
    let before = listing(&mut entries, deadline)?;
    let mut observations = Vec::new();
    for fd in &before {
        check_deadline(deadline)?;
        let path = root.join(fd.to_string());
        let metadata = fs::metadata(&path)?;
        let record = evidence(&fdinfo, *fd)?;
        if *fd > 2 && record.0 & nix::libc::O_CLOEXEC as u64 == 0 {
            return Err(fd_refusal("fd-missing-cloexec", *fd));
        }
        observations.push((*fd, metadata.dev(), metadata.ino(), record));
    }
    for (fd, dev, ino, record) in observations {
        check_deadline(deadline)?;
        let metadata = fs::metadata(root.join(fd.to_string()))?;
        if metadata.dev() != dev || metadata.ino() != ino {
            return Err(fd_refusal("fd-target-identity-changed", fd));
        }
        let current = evidence(&fdinfo, fd)?;
        if current.0 != record.0 {
            return Err(fd_refusal("fd-flags-changed", fd));
        }
        if current.1 != record.1 || current.2 != record.2 {
            return Err(fd_refusal("fdinfo-virtual-file-identity-changed", fd));
        }
    }
    if listing(&mut entries, deadline)? != before {
        return Err(refusal("inventory-membership-changed"));
    }
    let path = base.join("fd").join(executable.as_raw_fd().to_string());
    let held = executable.metadata()?;
    let selected = fs::metadata(&path)?;
    if held.dev() != selected.dev() || held.ino() != selected.ino() {
        return Err(refusal("proc-executable-descriptor-identity"));
    }
    use std::os::unix::ffi::OsStrExt;
    check_deadline(deadline)?;
    CString::new(path.as_os_str().as_bytes()).map_err(|_| refusal("proc-executable-path-cstring"))
}
