use hf_domain::environment::environment_fits;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
#[derive(Clone, Debug)]
pub struct SpawnSpec {
    pub executable: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub capture_limit: usize,
}
/// Argument budget; the environment has its own shared bounds.
const MAX_ARGS: usize = 128;
const MAX_ARG_BYTES: usize = 65536;
impl SpawnSpec {
    pub(super) fn validate(&self) -> io::Result<()> {
        let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidInput, message);
        if self.args.len() > MAX_ARGS
            || self.executable.as_os_str().len() > 4096
            || self.cwd.as_os_str().len() > 4096
        {
            return Err(invalid("spawn input count/path exceeds bound"));
        }
        let arg_bytes = self
            .args
            .iter()
            .try_fold(0_usize, |sum, arg| sum.checked_add(arg.len()))
            .ok_or_else(|| invalid("spawn size overflow"))?;
        environment_fits(self.environment.iter().map(|(k, v)| (k.len(), v.len())))
            .map_err(|_| invalid("spawn environment exceeds bound"))?;
        if !self.executable.is_absolute()
            || !self.cwd.is_absolute()
            || arg_bytes > MAX_ARG_BYTES
            || self.capture_limit > 1_048_576
        {
            return Err(invalid("invalid bounded spawn specification"));
        }
        Ok(())
    }
}
