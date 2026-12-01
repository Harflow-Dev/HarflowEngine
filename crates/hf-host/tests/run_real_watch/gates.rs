use super::Budget;
use std::{
    io::Write,
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant},
};

/// Owns each accepted pulse separately and releases queued pulse/tail gates before Guard.
pub struct Gates {
    pulse: UnixListener,
    tail: UnixListener,
    held: Option<UnixStream>,
    drained: bool,
}
impl Gates {
    pub fn new(pulse: UnixListener, tail: UnixListener) -> Self {
        Self {
            pulse,
            tail,
            held: None,
            drained: false,
        }
    }
    pub fn accept(&mut self, tail: bool, end: Instant, budget: &Budget) {
        assert!(self.held.is_none(), "stale accepted connection");
        loop {
            let listener = if tail { &self.tail } else { &self.pulse };
            if let Ok((stream, _)) = listener.accept() {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_millis(250)))
                    .unwrap();
                self.held = Some(stream);
                return;
            }
            budget.wait(end, "gate readiness", Duration::from_millis(10));
        }
    }
    pub fn disarm(&mut self) {
        assert!(self.held.is_none(), "held connection at successful drain");
        self.drained = true;
    }
    pub fn release(&mut self) -> (Instant, Instant) {
        let began = Instant::now();
        self.held
            .take()
            .expect("no accepted gate")
            .write_all(b"1")
            .unwrap();
        (began, Instant::now())
    }
}
impl Drop for Gates {
    fn drop(&mut self) {
        if self.drained {
            return;
        }
        let end = Instant::now() + Duration::from_secs(2);
        if let Some(mut stream) = self.held.take() {
            let _ = stream.write_all(b"1");
        }
        while Instant::now() < end {
            for listener in [&self.pulse, &self.tail] {
                if let Ok((mut stream, _)) = listener.accept() {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(left.min(Duration::from_millis(50))));
                    let _ = stream.write_all(b"1");
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
