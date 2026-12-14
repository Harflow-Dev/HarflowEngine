use super::*;
impl RetainedOwnedChild {
    /// Private fixed-helper handoff. Failure after FD transfer is classified as
    /// pipe loss; no capture retry or fabricated EOF is permitted.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn start_private_fixture_capture_reader(
        &mut self,
        origin: super::super::CaptureOrigin,
        deadline: Instant,
    ) -> io::Result<super::super::PrivateFixtureCaptureReader> {
        let (out, err) = self.transfer_capture_pipes(&origin, Some(deadline))?;
        startup_loss(super::super::reader_loop::start(origin, out, err, deadline))
    }
    /// Production drainage has no foreground lifetime or cumulative byte cutoff.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn start_capture_reader(
        &mut self,
        origin: super::super::CaptureOrigin,
        policy: super::super::ReaderPolicy,
    ) -> io::Result<super::super::PrivateFixtureCaptureReader> {
        let (out, err) = self.transfer_capture_pipes(&origin, None)?;
        startup_loss(super::super::reader_loop::start_production(
            origin, out, err, policy,
        ))
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn transfer_capture_pipes(
        &mut self,
        origin: &super::super::CaptureOrigin,
        deadline: Option<Instant>,
    ) -> io::Result<(File, File)> {
        if self.registered.as_ref() != Some(&origin.child)
            || self.initialization != SpawnInitialization::Ready
            || self.capture != Capture::default()
            || self.stdout.is_none()
            || self.stderr.is_none()
            || deadline.is_some_and(|end| Instant::now() >= end)
        {
            return Err(io::Error::other("capture handoff refused before transfer"));
        }
        let out = self
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout absent"))?;
        let err = self
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("stderr absent"))?;
        self.capture_transferred = true;
        Ok((out, err))
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn startup_loss(
    result: io::Result<super::super::PrivateFixtureCaptureReader>,
) -> io::Result<super::super::PrivateFixtureCaptureReader> {
    result.map_err(|error| io::Error::other(format!("private capture startup pipe loss: {error}")))
}
