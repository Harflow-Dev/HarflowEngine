//! Deadline-bound output on a process-owned pipe.
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::stat::{SFlag, fstat},
};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    time::Instant,
};

/// Write prevalidated frames to one dedicated pipe under a shared deadline.
/// The caller owns the write endpoint and any partial bytes are provisional.
/// Rust's process runtime ignores SIGPIPE, so a disconnected pipe reports EPIPE.
pub fn write_frames(
    pipe: &impl AsFd,
    frames: impl IntoIterator<Item = impl AsRef<[u8]>>,
    deadline: Instant,
) -> io::Result<()> {
    remaining(deadline)?;
    let fd = pipe.as_fd();
    if !SFlag::from_bits_truncate(fstat(fd)?.st_mode).contains(SFlag::S_IFIFO) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a dedicated output pipe",
        ));
    }
    let original = OFlag::from_bits_retain(fcntl(fd, FcntlArg::F_GETFL)?);
    fcntl(fd, FcntlArg::F_SETFL(original | OFlag::O_NONBLOCK))?;
    let result = frames
        .into_iter()
        .try_for_each(|frame| write_frame(fd, frame.as_ref(), deadline));
    let restore = fcntl(fd, FcntlArg::F_SETFL(original)).map_err(io::Error::from);
    result
        .and(restore)
        .and_then(|_| remaining(deadline).map(|_| ()))
}

fn remaining(deadline: Instant) -> io::Result<PollTimeout> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "output deadline elapsed",
        ));
    }
    // poll truncates sub-millisecond durations. Round those up and recheck the clock.
    let rounded = left.max(std::time::Duration::from_millis(1));
    Ok(PollTimeout::try_from(rounded).unwrap_or(PollTimeout::MAX))
}

fn write_frame(fd: BorrowedFd<'_>, mut bytes: &[u8], deadline: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        let mut descriptors = [PollFd::new(fd, PollFlags::POLLOUT)];
        match poll(&mut descriptors, remaining(deadline)?) {
            Ok(0) | Err(Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => (),
        }
        let events = descriptors[0].revents().unwrap_or(PollFlags::POLLNVAL);
        if events.intersects(PollFlags::POLLHUP | PollFlags::POLLERR | PollFlags::POLLNVAL) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "output pipe closed",
            ));
        }
        remaining(deadline)?;
        match nix::unistd::write(fd, bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "output made no progress",
                ));
            }
            Ok(n) => bytes = &bytes[n..],
            Err(Errno::EAGAIN | Errno::EINTR) => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
