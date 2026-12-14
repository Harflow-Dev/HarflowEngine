//! Linux GNU retained spawn with pinned executable, cwd and explicit descriptors.
use super::SpawnSpec;
use nix::unistd::Pid;
use std::{
    collections::BTreeSet,
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    time::Instant,
};
#[path = "linux_spawn_audit.rs"]
mod audit;
#[path = "linux_spawn_pin.rs"]
mod pin;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StdinSource {
    Pipe,
    Null,
}
pub(super) struct Spawned {
    pub pid: Pid,
    pub input: Option<File>,
    pub output: File,
    pub error: File,
    pub qualified: bool,
}
fn refusal(category: &'static str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Linux spawn qualification refused: {category}"),
    )
}
fn strings(spec: &SpawnSpec) -> io::Result<(Vec<CString>, Vec<CString>)> {
    let mut args = vec![
        CString::new(spec.executable.as_os_str().as_bytes())
            .map_err(|_| refusal("argv-executable-cstring"))?,
    ];
    for arg in &spec.args {
        args.push(CString::new(arg.as_bytes()).map_err(|_| refusal("argv-argument-cstring"))?);
    }
    let mut keys = BTreeSet::new();
    let mut env = Vec::new();
    for (key, value) in &spec.environment {
        let key = key.as_bytes();
        if key.is_empty() || key.contains(&b'=') || !keys.insert(key) {
            return Err(refusal("environment-key-shape-or-duplicate"));
        }
        let mut record = key.to_vec();
        record.push(b'=');
        record.extend_from_slice(value.as_bytes());
        env.push(CString::new(record).map_err(|_| refusal("environment-record-cstring"))?);
    }
    Ok((args, env))
}
fn normalize(fd: OwnedFd) -> io::Result<File> {
    if fd.as_raw_fd() >= 3 {
        Ok(File::from(fd))
    } else {
        Ok(File::from(rustix::io::fcntl_dupfd_cloexec(fd.as_fd(), 3)?))
    }
}
fn pipe() -> io::Result<(File, File)> {
    let (read, write) = std::io::pipe()?;
    Ok((normalize(read.into())?, normalize(write.into())?))
}
pub(super) fn spawn(spec: &SpawnSpec, deadline: Instant) -> io::Result<Spawned> {
    spawn_group(spec, deadline, false, StdinSource::Pipe)
}
pub(super) fn spawn_group(
    spec: &SpawnSpec,
    deadline: Instant,
    inherit: bool,
    stdin: StdinSource,
) -> io::Result<Spawned> {
    let executable = pin::executable(&spec.executable)?;
    let cwd = pin::directory(&spec.cwd)?;
    let (args, env) = strings(spec)?;
    let (input_child, input) = match stdin {
        StdinSource::Pipe => {
            let (child, parent) = pipe()?;
            (child, Some(parent))
        }
        StdinSource::Null => (normalize(File::open("/dev/null")?.into())?, None),
    };
    let (output, output_child) = pipe()?;
    let (error, error_child) = pipe()?;
    let path = audit::audit(&executable, deadline)?;
    #[cfg(test)]
    test_after_audit();
    if Instant::now() >= deadline {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "spawn deadline"));
    }
    let (pid, qualified) = hf_sys::spawn(
        &path,
        &args,
        &env,
        hf_sys::SpawnDescriptors {
            executable: executable.as_fd(),
            cwd: cwd.as_fd(),
            stdin: input_child.as_fd(),
            stdout: output_child.as_fd(),
            stderr: error_child.as_fd(),
        },
        inherit,
    )?;
    #[cfg(test)]
    test_after_spawn();
    // The selected inode and directory remain held through spawn. Once a PID is
    // returned all later failures are represented on the retained owner.
    Ok(Spawned {
        pid: Pid::from_raw(pid),
        input,
        output,
        error,
        qualified,
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static AFTER_SPAWN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    pub(super) static AFTER_AUDIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
fn test_after_audit() {
    AFTER_AUDIT.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}
#[cfg(test)]
fn test_after_spawn() {
    AFTER_SPAWN.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}
#[cfg(test)]
#[path = "linux_spawn_tests.rs"]
mod tests;
