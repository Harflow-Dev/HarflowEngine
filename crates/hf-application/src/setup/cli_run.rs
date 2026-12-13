//! `run_cli`: one client command, run from the home directory with stdin closed and a 60 second
//! limit, judged from its exit and its combined output.
use super::{
    context::{Ctx, Fault},
    port::{RunOutcome, RunRequest},
};
use hf_domain::setup::{cli_client::Observed, pystr};

const TIMEOUT_SECONDS: u64 = 60;

/// Why a command that ran cannot be trusted. The classes stay apart so each can be reported and
/// tested; all of them leave the command's effect unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Untrusted {
    /// A process it left behind could not be killed or reaped.
    Cleanup,
    /// A pipe could not be read.
    Capture,
    /// A pipe was still open after the process was gone, so the output may be a prefix.
    Incomplete,
    /// More than 1 MiB of output.
    Overflow,
}

/// The outcome of one command. `returncode` is `None` when it never reported one: it timed out,
/// could not start, or could not be observed to the end (then `output` says why).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CliRun {
    pub returncode: Option<i32>,
    pub output: String,
    pub timed_out: bool,
    /// Set when the output must not be parsed (`output` is then the explanation).
    pub untrusted: Option<Untrusted>,
}

impl CliRun {
    pub fn ok(&self) -> bool {
        self.returncode == Some(0)
    }

    /// The stripped output, or an ellipsis and its last 600 characters.
    pub fn tail(&self) -> String {
        pystr::tail(&self.output)
    }

    /// What the CLI clients judge from: an untrusted run is never read for confirmations.
    pub fn observed(&self) -> Observed {
        if self.untrusted.is_some() {
            Observed::Untrusted(self.output.clone())
        } else if self.timed_out {
            Observed::TimedOut
        } else {
            Observed::Exit {
                code: self.returncode,
                output: self.output.clone(),
            }
        }
    }

    fn without_exit(output: impl Into<String>, timed_out: bool) -> Self {
        Self {
            returncode: None,
            output: output.into(),
            timed_out,
            untrusted: None,
        }
    }

    fn untrusted(class: Untrusted, why: String) -> Self {
        Self {
            untrusted: Some(class),
            ..Self::without_exit(why, false)
        }
    }
}

/// What stops the output from being trusted, in Python's wording where it has one.
fn run_fault(outcome: &RunOutcome) -> Option<(Untrusted, String)> {
    if let Some(cleanup) = &outcome.cleanup_error {
        let why = format!("the command could not be cleaned up: {cleanup}");
        return Some((Untrusted::Cleanup, why));
    }
    if let Some(error) = &outcome.capture_error {
        let why = format!("the command's output could not be read: {error}");
        return Some((Untrusted::Capture, why));
    }
    if outcome.capture_incomplete {
        let why = "the command's output did not finish".to_owned();
        return Some((Untrusted::Incomplete, why));
    }
    outcome.overflow.then(|| {
        let why = "the command printed more than 1 MiB of output".to_owned();
        (Untrusted::Overflow, why)
    })
}

fn decode(bytes: &[u8]) -> Result<String, Fault> {
    match pystr::utf8_error_text(bytes) {
        Some(text) => Err(text),
        None => Ok(pystr::universal_newlines(&String::from_utf8_lossy(bytes))),
    }
}

/// Undecodable output is a fault of the whole client step, as Python's decode error is.
pub(super) fn run_cli(ctx: &Ctx, argv: &[String]) -> Result<CliRun, Fault> {
    let request = RunRequest {
        argv: argv.to_vec(),
        cwd: Some(ctx.home()?),
        stdin_null: true,
        timeout_seconds: TIMEOUT_SECONDS,
    };
    let outcome = ctx.port.run(&request);
    if let Some(launch) = outcome.launch_error {
        return Ok(CliRun::without_exit(launch, false));
    }
    // A run that could not be cleaned up is uncertain even when it also timed out.
    if let Some((class, why)) = run_fault(&outcome) {
        return Ok(CliRun::untrusted(class, why));
    }
    if outcome.timed_out {
        return Ok(CliRun::without_exit("", true));
    }
    let output = [decode(&outcome.stdout)?, decode(&outcome.stderr)?].concat();
    Ok(CliRun {
        returncode: outcome.exit,
        output,
        timed_out: false,
        untrusted: None,
    })
}
