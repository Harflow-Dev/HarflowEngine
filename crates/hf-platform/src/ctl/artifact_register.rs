//! The path authority and the file binding of `register-artifact`. The requested spelling is
//! made canonical, judged on the lexical and the canonical spelling, and then opened through
//! no-follow directory descriptors; the observation is `fstat` of that descriptor, checked
//! against what the walk named. Nothing is read from the file.
use super::{
    artifact_authority::{Shared, Verdict, judge},
    artifact_target::system_account,
    kernel_spelling::{SpellFailure, spell},
    operation_id::OsOperationIds,
};
use hf_application::ctl::{artifact_register::Target, state_inspect::OperationIdPort};
use hf_domain::ctl::{history::Observation, text::py_repr};
use nix::{
    errno::Errno,
    fcntl::{OFlag, open, openat},
    libc,
    sys::stat::{Mode, fstat, fstatat},
    unistd::{AccessFlags, access},
};
use std::{
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
};

const TEXT_MAX: usize = 4096;
const NOT_REGULAR: &str = "Artifact must be an existing regular file";

/// A fresh version 4 UUID in its hyphenated text form; `None` when the random source fails.
pub fn artifact_id() -> Option<String> {
    let raw = super::workflow_ids::DrawnWorkflowId::from_random_hex(&OsOperationIds.fresh()?)?;
    let hex = raw.as_str();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// Judges and observes the targets of one command.
pub struct RegisterTargets {
    account: Box<dyn Fn() -> Result<String, String>>,
    shared: Shared,
}

impl RegisterTargets {
    pub fn new() -> Self {
        Self::with_account(system_account)
    }

    pub fn with_account(account: impl Fn() -> Result<String, String> + 'static) -> Self {
        Self {
            account: Box::new(account),
            shared: Shared::default(),
        }
    }

    /// The target named by `spelling` for a task whose repository is `repo_path`, or the
    /// reference's message for why not.
    pub fn observe(&self, repo_path: &str, spelling: &str) -> Result<Target, String> {
        if spelling.len() > TEXT_MAX {
            return Err("path must be a string of at most 4096 UTF-8 bytes".into());
        }
        let normalized: PathBuf = Path::new(spelling).components().collect();
        let recorded = Path::new(repo_path);
        let repo = canonical(recorded).ok();
        if !normalized.is_absolute() && repo.is_none() {
            return Err("Recorded repository authority is unavailable".into());
        }
        let joined = match (&repo, normalized.is_absolute()) {
            (_, true) => normalized.clone(),
            (Some(repo), false) => repo.join(&normalized),
            (None, false) => return Err("Recorded repository authority is unavailable".into()),
        };
        let target = canonical(&joined).map_err(|error| failure_text(&error, &joined))?;
        let lexical = if normalized.is_absolute() {
            normalized
        } else {
            recorded.join(&normalized)
        };
        let verdict = judge(&self.shared, &*self.account, repo_path, &lexical, &target);
        match verdict {
            Some(Verdict::Allowed) => {}
            Some(Verdict::ProtectedState) => {
                return Err("Artifact is in protected bridge or backend state".into());
            }
            Some(Verdict::ProtectedConfiguration) => {
                return Err("Artifact is in protected backend configuration".into());
            }
            Some(Verdict::Outside) => {
                return Err("Artifact path has no valid covering task authority".into());
            }
            None => {
                return Err(self.shared.command_failure().unwrap_or_else(|| {
                    "Artifact path has no valid covering task authority".into()
                }));
            }
        }
        let text = target.to_str().unwrap_or_default();
        if text.len() > TEXT_MAX {
            return Err("canonical path must be a string of at most 4096 UTF-8 bytes".into());
        }
        let observation = regular_stat(&target)?;
        if access(&target, AccessFlags::R_OK).is_err() {
            return Err("Artifact file is inaccessible".into());
        }
        Ok(Target {
            path: text.to_owned(),
            observation,
        })
    }
}

impl Default for RegisterTargets {
    fn default() -> Self {
        Self::new()
    }
}

fn canonical(path: &Path) -> Result<PathBuf, SpellFailure> {
    spell(path, true)
}

/// `str(OSError)` as Python writes it for a failed open of `path`.
fn os_text(errno: Errno, path: &str) -> String {
    format!(
        "[Errno {}] {}: {}",
        errno as i32,
        errno.desc(),
        py_repr(path)
    )
}

fn failure_text(failure: &SpellFailure, path: &Path) -> String {
    match failure {
        SpellFailure::Errno(errno) => os_text(*errno, &path.to_string_lossy()),
        SpellFailure::Other => "kernel path spelling is not absolute".into(),
    }
}

fn directory_flags() -> OFlag {
    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC
}

/// Metadata-oriented, non-blocking: the descriptor is only ever `fstat`ed.
fn final_flags() -> OFlag {
    OFlag::from_bits_retain(libc::O_EVTONLY)
        | OFlag::O_NOFOLLOW
        | OFlag::O_NONBLOCK
        | OFlag::O_CLOEXEC
}

/// `fstat` of the regular file reached through no-follow directory descriptors, one per
/// component, cross-checked against what the walk names.
fn regular_stat(path: &Path) -> Result<Observation, String> {
    let step = |errno: Errno, name: &str| os_text(errno, name);
    let mut directory: OwnedFd =
        open("/", directory_flags(), Mode::empty()).map_err(|e| step(e, "/"))?;
    let names: Vec<_> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let Some((last, parents)) = names.split_last() else {
        return Err(NOT_REGULAR.into());
    };
    for name in parents {
        directory = openat(&directory, *name, directory_flags(), Mode::empty())
            .map_err(|e| step(e, &name.to_string_lossy()))?;
    }
    let leaf = last.to_string_lossy();
    let file =
        openat(&directory, *last, final_flags(), Mode::empty()).map_err(|e| step(e, &leaf))?;
    let stat = fstat(&file).map_err(|_| NOT_REGULAR.to_string())?;
    if u32::from(stat.st_mode) & u32::from(libc::S_IFMT) != u32::from(libc::S_IFREG) {
        return Err(NOT_REGULAR.into());
    }
    let named = fstatat(&directory, *last, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW)
        .map_err(|_| NOT_REGULAR.to_string())?;
    if (named.st_dev, named.st_ino) != (stat.st_dev, stat.st_ino) {
        return Err(NOT_REGULAR.into());
    }
    let nanos = i128::from(stat.st_mtime) * 1_000_000_000 + i128::from(stat.st_mtime_nsec);
    Ok(Observation {
        device: stat.st_dev as u64,
        inode: stat.st_ino,
        size: u64::try_from(stat.st_size).map_err(|_| NOT_REGULAR.to_string())?,
        mtime_ns: i64::try_from(nanos).map_err(|_| NOT_REGULAR.to_string())?,
    })
}
