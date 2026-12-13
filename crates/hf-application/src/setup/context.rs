//! What every client inspection shares: the port, the `--desktop-config` override and `HOME`.
use super::port::{EnvValue, FileRead, SetupPort};
use hf_domain::setup::{pypath::home_dir, pystr::universal_newlines};

#[derive(Clone, Copy)]
pub(super) struct Ctx<'a> {
    pub port: &'a dyn SetupPort,
    pub desktop_config: Option<&'a str>,
}

/// An inspection that could not run, with the text Python's `str(exc)` would carry.
pub(super) type Fault = String;

impl Ctx<'_> {
    /// A variable that is set to text; unset is `None`, and non-UTF-8 is a fault.
    pub fn env(&self, name: &str) -> Result<Option<String>, Fault> {
        match self.port.env(name) {
            EnvValue::Unset => Ok(None),
            EnvValue::Utf8(value) => Ok(Some(value)),
            EnvValue::Other => Err(format!("{name} is not valid UTF-8")),
        }
    }

    /// `Path.home()`.
    pub fn home(&self) -> Result<String, Fault> {
        home_dir(self.env("HOME")?.as_deref())
            .ok_or_else(|| "Could not determine home directory.".to_owned())
    }

    /// The file's text, `None` when it is absent, and every other failure as a fault.
    pub fn read_optional(&self, path: &str) -> Result<Option<String>, Fault> {
        match self.port.read_file(path) {
            FileRead::Missing => Ok(None),
            FileRead::Text(text) => Ok(Some(universal_newlines(&text))),
            FileRead::Failed(message) | FileRead::NotUtf8(message) => Err(message),
        }
    }
}

/// Whether a client can be inspected at all. A fault while finding out is `Err`, not "no".
pub(super) struct Availability {
    pub available: bool,
    pub reason: Option<String>,
}

impl Availability {
    pub fn yes() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub fn no(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
        }
    }
}

/// The availability of a client driven through its own binary on `PATH`.
pub(super) fn cli_availability(ctx: &Ctx, binary: &str) -> Availability {
    if ctx.port.which(binary).is_some() {
        Availability::yes()
    } else {
        Availability::no(format!("`{binary}` is not on PATH"))
    }
}
