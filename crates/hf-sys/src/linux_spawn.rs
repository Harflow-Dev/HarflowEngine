//! GNU libc >= 2.34 file actions; no alternate spawn path is provided.
use std::{
    ffi::{CStr, CString},
    io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, BorrowedFd},
};
/// Every source is borrowed until posix_spawn has completed its file actions.
pub struct SpawnDescriptors<'a> {
    pub executable: BorrowedFd<'a>,
    pub cwd: BorrowedFd<'a>,
    pub stdin: BorrowedFd<'a>,
    pub stdout: BorrowedFd<'a>,
    pub stderr: BorrowedFd<'a>,
}
fn checked(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}
fn checked_errno(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
fn pointers(strings: &[CString]) -> Vec<*mut libc::c_char> {
    strings
        .iter()
        .map(|value| value.as_ptr().cast_mut())
        .chain(std::iter::once(std::ptr::null_mut()))
        .collect()
}
fn validate(args: &[CString], fds: &SpawnDescriptors<'_>) -> io::Result<()> {
    if args.is_empty()
        || [fds.stdin, fds.stdout, fds.stderr, fds.cwd, fds.executable]
            .iter()
            .any(|fd| fd.as_raw_fd() < 3)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "normalized spawn descriptors and argv required",
        ));
    }
    Ok(())
}
/// Launches the held native executable through its validated parent procfs pathname.
/// Returned PID always transfers wait custody, including cleanup-error cases.
pub fn spawn(
    path: &CStr,
    args: &[CString],
    env: &[CString],
    fds: SpawnDescriptors<'_>,
    inherit: bool,
) -> io::Result<(i32, bool)> {
    validate(args, &fds)?;
    let argv = pointers(args);
    let envp = pointers(env);
    let mut actions = MaybeUninit::<libc::posix_spawn_file_actions_t>::uninit();
    let mut attrs = MaybeUninit::<libc::posix_spawnattr_t>::uninit();
    let mut defaults = MaybeUninit::<libc::sigset_t>::uninit();
    let mut mask = MaybeUninit::<libc::sigset_t>::uninit();
    let mut pid = 0;
    let act = actions.as_mut_ptr();
    let attr = attrs.as_mut_ptr();
    // SAFETY: libc owns initialization/layout. All objects are used only after
    // successful initialization and destroyed exactly once. CString pointer arrays
    // are terminated and live for the call; descriptor borrows retain their owners.
    // File actions duplicate stdio before fchdir and closefrom. The executable FD
    // remains held in this parent while the child resolves the numeric proc path.
    #[expect(unsafe_code, reason = "reviewed GNU retained-child spawn boundary")]
    let result = unsafe {
        checked(libc::posix_spawn_file_actions_init(act))?;
        let attr_init = libc::posix_spawnattr_init(attr);
        if attr_init != 0 {
            let cleanup = libc::posix_spawn_file_actions_destroy(act);
            return checked(attr_init)
                .and(checked(cleanup))
                .map(|()| (0, false));
        }
        let configured = (|| {
            for (fd, target) in [(fds.stdin, 0), (fds.stdout, 1), (fds.stderr, 2)] {
                checked(libc::posix_spawn_file_actions_adddup2(
                    act,
                    fd.as_raw_fd(),
                    target,
                ))?;
            }
            checked(libc::posix_spawn_file_actions_addfchdir_np(
                act,
                fds.cwd.as_raw_fd(),
            ))?;
            checked(libc::posix_spawn_file_actions_addclosefrom_np(act, 3))?;
            checked_errno(libc::sigfillset(defaults.as_mut_ptr()))?;
            checked_errno(libc::sigemptyset(mask.as_mut_ptr()))?;
            checked(libc::posix_spawnattr_setsigdefault(attr, defaults.as_ptr()))?;
            checked(libc::posix_spawnattr_setsigmask(attr, mask.as_ptr()))?;
            let mut flags = libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETSIGMASK;
            if !inherit {
                flags |= libc::POSIX_SPAWN_SETPGROUP;
                checked(libc::posix_spawnattr_setpgroup(attr, 0))?;
            }
            checked(libc::posix_spawnattr_setflags(attr, flags as libc::c_short))?;
            checked(libc::posix_spawn(
                &mut pid,
                path.as_ptr(),
                actions.as_ptr(),
                attrs.as_ptr(),
                argv.as_ptr(),
                envp.as_ptr(),
            ))
        })();
        let attr_cleanup = libc::posix_spawnattr_destroy(attr);
        let action_cleanup = libc::posix_spawn_file_actions_destroy(act);
        if pid > 0 {
            Ok((
                pid,
                configured.is_ok() && attr_cleanup == 0 && action_cleanup == 0,
            ))
        } else {
            configured
                .and(checked(attr_cleanup))
                .and(checked(action_cleanup))
                .and(Err(io::Error::other("spawn returned no child PID")))
        }
    };
    // Keep the executable borrow part of the call's lifetime, including cleanup.
    let _ = fds.executable;
    result
}
