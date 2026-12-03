use super::policy::{Action, Observation, Policy, Role};
use super::wire::{decode, line, number, reply};
use hf_application::process::IdentityPort;
use hf_domain::process::{IdentityObservation, ProcessIdentity};
use hf_platform::process::{MacIdentity, observed_executable_path, sample_survivor};
use nix::{
    sys::signal::{Signal, kill},
    unistd::{Pid, getpgid, getsid, getuid},
};
use std::{
    io,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Entry {
    identity: ProcessIdentity,
    path: PathBuf,
    parent: u32,
    controller: Option<ProcessIdentity>,
}
struct Server {
    entries: [Option<Entry>; 3],
    policy: Policy,
    sealed: bool,
    term_at: [Option<Instant>; 3],
    inventory: super::inventory::Inventory,
}
fn failure() -> io::Error {
    io::Error::other("D16 custody protocol refusal")
}
fn role(value: &str) -> io::Result<Role> {
    match value {
        "owner" => Ok(Role::Owner),
        "writer" => Ok(Role::Writer),
        "fake" => Ok(Role::Fake),
        _ => Err(failure()),
    }
}
pub(super) fn pre_reap_role(sealed: bool, words: &[&str]) -> Option<Role> {
    match words {
        ["pre-reap", name] if sealed => role(name).ok().filter(|role| *role != Role::Fake),
        _ => None,
    }
}
fn snapshot(expected: &ProcessIdentity) -> io::Result<(u32, i32, i32, bool, PathBuf)> {
    let deadline = Instant::now() + Duration::from_secs(1);
    if MacIdentity.identity(expected.pid()).as_ref() != Some(expected) {
        return Err(failure());
    }
    let sample = sample_survivor(expected.pid(), deadline).ok_or_else(failure)?;
    let native = Pid::from_raw(i32::try_from(expected.pid()).map_err(|_| failure())?);
    let info = libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(native.as_raw(), 0)
        .map_err(|_| failure())?;
    let group = getpgid(Some(native)).map_err(|_| failure())?.as_raw();
    let session = getsid(Some(native)).map_err(|_| failure())?.as_raw();
    let path = observed_executable_path(expected, deadline)?;
    if info.pbi_uid != getuid().as_raw()
        || sample.identity != *expected
        || MacIdentity.identity(expected.pid()).as_ref() != Some(expected)
        || Instant::now() >= deadline
    {
        return Err(failure());
    }
    Ok((sample.ppid, group, session, sample.zombie, path))
}
fn exited(expected: &ProcessIdentity) -> Option<bool> {
    let sample = sample_survivor(expected.pid(), Instant::now() + Duration::from_secs(1))?;
    if sample.identity != *expected
        || MacIdentity.identity(expected.pid()).as_ref() != Some(expected)
    {
        return None;
    }
    Some(sample.zombie)
}
impl Server {
    fn validate_seal(&self) -> io::Result<()> {
        let owner = self.entries[Role::Owner.index()]
            .as_ref()
            .ok_or_else(failure)?;
        let (_, group, session, zombie, _) = snapshot(&owner.identity)?;
        if group != owner.identity.pid() as i32 || session != group || zombie {
            return Err(failure());
        }
        for role in [Role::Writer, Role::Fake] {
            let entry = self.entries[role.index()].as_ref().ok_or_else(failure)?;
            let (parent, child_group, child_session, zombie, _) = snapshot(&entry.identity)?;
            if parent != owner.identity.pid()
                || child_group != group
                || child_session != session
                || zombie
                || entry.identity.boot_uuid() != owner.identity.boot_uuid()
                || (role == Role::Writer && entry.path != owner.path)
            {
                return Err(failure());
            }
        }
        snapshot(&owner.identity)?;
        Ok(())
    }
    fn helpers_clear(&mut self) -> io::Result<bool> {
        let owner = self.entries[Role::Owner.index()]
            .as_ref()
            .ok_or_else(failure)?;
        snapshot(&owner.identity)?;
        let rows = self.inventory.table()?;
        let mut seen_owner = false;
        for (pid, parent, group) in rows {
            if pid == owner.identity.pid() {
                seen_owner = true;
                continue;
            }
            if parent != owner.identity.pid() && group != owner.identity.pid() {
                continue;
            }
            let Some(entry) = self
                .entries
                .iter()
                .flatten()
                .find(|entry| entry.identity.pid() == pid)
            else {
                return Ok(false);
            };
            if exited(&entry.identity) != Some(true) {
                return Ok(false);
            }
        }
        snapshot(&owner.identity)?;
        Ok(seen_owner)
    }
    fn observe(&mut self, role: Role) -> io::Result<Observation> {
        let entry = self.entries[role.index()].as_ref().ok_or_else(failure)?;
        let value = match MacIdentity.observe(&entry.identity) {
            IdentityObservation::Dead => Observation::Dead,
            IdentityObservation::Mismatch => Observation::Mismatch,
            IdentityObservation::Unknown => Observation::Unknown,
            IdentityObservation::Matching if exited(&entry.identity) == Some(true) => {
                Observation::Exited
            }
            IdentityObservation::Matching => match snapshot(&entry.identity) {
                Ok((_, _, _, false, path)) if path == entry.path => Observation::Matching,
                _ => Observation::Unknown,
            },
        };
        self.policy.record(role, value);
        Ok(value)
    }
    fn signal(&mut self, name: &str, action: &str) -> io::Result<String> {
        if self.inventory.blocked() {
            return Err(failure());
        }
        let role = role(name)?;
        if role == Role::Fake {
            return Err(failure());
        }
        self.observe(Role::Fake)?;
        self.observe(Role::Writer)?;
        self.observe(Role::Owner)?;
        let (action, signal) = match action {
            "term" => (Action::Term, Signal::SIGTERM),
            "kill" => (Action::Kill, Signal::SIGKILL),
            _ => return Err(failure()),
        };
        if action == Action::Kill
            && !self.term_at[role.index()].is_some_and(|at| at.elapsed() >= Duration::from_secs(2))
        {
            return Err(failure());
        }
        let clear = role != Role::Owner || self.helpers_clear()?;
        self.policy
            .authorize(role, action, clear)
            .map_err(|_| failure())?;
        if action == Action::Term {
            self.term_at[role.index()] = Some(Instant::now());
        }
        let entry = self.entries[role.index()].as_ref().ok_or_else(failure)?;
        self.final_signal_check(role, entry)?;
        // External full-identity checks and PID signal remain non-atomic. No
        // logging or subprocess is inserted into this residual race window.
        let result = kill(
            Pid::from_raw(i32::try_from(entry.identity.pid()).map_err(|_| failure())?),
            signal,
        );
        Ok(format!(
            "signal {}",
            if result.is_ok() { "sent" } else { "failed" }
        ))
    }
    fn final_signal_check(&self, role: Role, entry: &Entry) -> io::Result<()> {
        let owner = self.entries[Role::Owner.index()]
            .as_ref()
            .ok_or_else(failure)?;
        if role == Role::Writer {
            let (_, group, session, zombie, path) = snapshot(&owner.identity)?;
            if group != owner.identity.pid() as i32
                || session != group
                || zombie
                || path != owner.path
            {
                return Err(failure());
            }
        }
        let (parent, group, session, zombie, path) = snapshot(&entry.identity)?;
        if path != entry.path || zombie {
            return Err(failure());
        }
        if role == Role::Writer
            && (parent != owner.identity.pid()
                || group != owner.identity.pid() as i32
                || session != group
                || MacIdentity.identity(owner.identity.pid()).as_ref() != Some(&owner.identity))
        {
            return Err(failure());
        }
        if MacIdentity.identity(entry.identity.pid()).as_ref() != Some(&entry.identity) {
            return Err(failure());
        }
        Ok(())
    }
    fn sample(&self, pid: &str) -> io::Result<String> {
        let pid = u32::try_from(number(pid)?).map_err(|_| failure())?;
        let id = MacIdentity.identity(pid).ok_or_else(failure)?;
        let (parent, group, session, zombie, path) = snapshot(&id)?;
        let hex: String = path
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        Ok(format!(
            "sample {} {} {} {} {} {} {} {} {}",
            id.pid(),
            id.start_seconds(),
            id.start_microseconds(),
            id.boot_uuid(),
            parent,
            group,
            session,
            u8::from(zombie),
            hex
        ))
    }
    fn command(&mut self, words: &[&str]) -> io::Result<String> {
        match words {
            ["sample", pid] => self.sample(pid),
            ["register", name, pid, sec, micros, boot, path] if !self.sealed => {
                let role = role(name)?;
                if self.entries[role.index()].is_some() {
                    return Err(failure());
                }
                let identity = ProcessIdentity::new(
                    u32::try_from(number(pid)?).map_err(|_| failure())?,
                    number(sec)?,
                    number(micros)?,
                    (*boot).to_owned(),
                )
                .map_err(|_| failure())?;
                if self
                    .entries
                    .iter()
                    .flatten()
                    .any(|item| item.identity.pid() == identity.pid())
                {
                    return Err(failure());
                }
                let path = decode(path)?;
                let registered = snapshot(&identity)?;
                if registered.4 != path {
                    return Err(failure());
                }
                self.entries[role.index()] = Some(Entry {
                    identity,
                    path,
                    parent: registered.0,
                    controller: if role == Role::Owner {
                        hf_platform::process::current_parent_identity()
                    } else {
                        None
                    },
                });
                Ok("registered".into())
            }
            ["seal"] if !self.sealed && self.entries.iter().all(Option::is_some) => {
                self.validate_seal()?;
                self.policy.seal().map_err(|_| failure())?;
                self.sealed = true;
                Ok("sealed".into())
            }
            ["observe", name] if self.sealed => {
                Ok(format!("observation {:?}", self.observe(role(name)?)?))
            }
            ["pre-reap", name] if self.sealed => {
                let selected = pre_reap_role(self.sealed, words).ok_or_else(failure)?;
                let entry = self.entries[selected.index()]
                    .as_ref()
                    .ok_or_else(failure)?;
                let parent = if selected == Role::Writer {
                    self.entries[Role::Owner.index()]
                        .as_ref()
                        .map(|owner| &owner.identity)
                } else {
                    entry.controller.as_ref()
                };
                Ok(format!(
                    "pre-reap {name} {}",
                    super::prereap::probe(
                        &entry.identity,
                        entry.parent,
                        parent,
                        selected == Role::Owner
                    )
                ))
            }
            ["signal", name, action] if self.sealed => self.signal(name, action),
            _ => Err(failure()),
        }
    }
}
pub fn run() -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut server = Server {
        entries: [None, None, None],
        policy: Policy::new(),
        sealed: false,
        term_at: [None, None, None],
        inventory: super::inventory::Inventory::default(),
    };
    for _ in 0..512 {
        let Some(line) = line(deadline)? else {
            return finish(&mut server, deadline);
        };
        let response = server.command(&line.split(' ').collect::<Vec<_>>());
        let response = response.unwrap_or_else(|_| match server.inventory.pending_pid() {
            Some(pid) => format!("refused pending-helper {pid}"),
            None => "refused".into(),
        });
        reply(&format!("D16/1 {response}\n"), deadline)?;
    }
    Err(failure())
}
fn finish(server: &mut Server, deadline: Instant) -> io::Result<()> {
    if let Err(error) = server.inventory.finish() {
        if let Some(pid) = server.inventory.pending_pid() {
            reply(&format!("D16/1 refused pending-helper {pid}\n"), deadline)?;
        }
        return Err(error);
    }
    Ok(())
}
