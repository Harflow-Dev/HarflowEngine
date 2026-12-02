use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    io,
    os::fd::AsFd,
    path::PathBuf,
    time::{Duration, Instant},
};
fn failure() -> io::Error {
    io::Error::other("D16 wire refusal")
}
pub(super) fn number(value: &str) -> io::Result<u64> {
    if value.is_empty() || !value.bytes().all(|x| x.is_ascii_digit()) {
        return Err(failure());
    }
    value.parse().map_err(|_| failure())
}
pub(super) fn decode(value: &str) -> io::Result<PathBuf> {
    if value.len() > 8192 || !value.len().is_multiple_of(2) {
        return Err(failure());
    }
    let bytes: Result<Vec<_>, _> = value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let text = std::str::from_utf8(pair).map_err(|_| failure())?;
            u8::from_str_radix(text, 16).map_err(|_| failure())
        })
        .collect();
    let bytes = bytes?;
    let path = PathBuf::from(std::str::from_utf8(&bytes).map_err(|_| failure())?);
    if !path.is_absolute() || bytes.contains(&0) {
        return Err(failure());
    }
    Ok(path)
}
pub(super) fn line(deadline: Instant) -> io::Result<Option<String>> {
    let input = io::stdin();
    let mut bytes = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || bytes.len() >= 8192 {
            return Err(failure());
        }
        let mut fds = [PollFd::new(input.as_fd(), PollFlags::POLLIN)];
        let timeout = PollTimeout::try_from(remaining.min(Duration::from_millis(100)))
            .map_err(|_| failure())?;
        if poll(&mut fds, timeout).map_err(|_| failure())? == 0 {
            continue;
        }
        let mut byte = [0];
        if nix::unistd::read(input.as_fd(), &mut byte).map_err(|_| failure())? == 0 {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(failure())
            };
        }
        if byte[0] == b'\n' {
            return String::from_utf8(bytes).map(Some).map_err(|_| failure());
        }
        if !byte[0].is_ascii() || byte[0].is_ascii_control() {
            return Err(failure());
        }
        bytes.push(byte[0]);
    }
}
pub(super) fn reply(text: &str, lifetime: Instant) -> io::Result<()> {
    use nix::fcntl::{FcntlArg, OFlag, fcntl};
    let stdout = io::stdout();
    let flags = fcntl(stdout.as_fd(), FcntlArg::F_GETFL).map_err(|_| failure())?;
    fcntl(
        stdout.as_fd(),
        FcntlArg::F_SETFL(OFlag::from_bits_truncate(flags) | OFlag::O_NONBLOCK),
    )
    .map_err(|_| failure())?;
    let deadline = lifetime.min(Instant::now() + Duration::from_secs(1));
    let mut bytes = text.as_bytes();
    while !bytes.is_empty() && Instant::now() < deadline {
        match nix::unistd::write(stdout.as_fd(), bytes) {
            Ok(0) => return Err(failure()),
            Ok(count) => bytes = &bytes[count..],
            Err(nix::errno::Errno::EAGAIN) => {
                let mut fds = [PollFd::new(stdout.as_fd(), PollFlags::POLLOUT)];
                poll(&mut fds, 20_u16).map_err(|_| failure())?;
            }
            Err(_) => return Err(failure()),
        }
    }
    if bytes.is_empty() {
        Ok(())
    } else {
        Err(failure())
    }
}
