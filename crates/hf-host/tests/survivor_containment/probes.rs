//! Probe oracle, process observation and report rules of the survivor containment test.
use super::support::{Scratch, run_args};
use hf_domain::{process::ProcessIdentity, workflow::json::Json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub const TERMINAL: [&str; 4] = ["completed", "failed", "timed_out", "cancelled"];

pub fn wait_for<T>(what: &str, within: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + within;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts the unrelated fake-agent copy with a sanitized descriptor table and returns its same
/// process identity after it reaches the test-owned gate.
pub fn spawn_stranger_at_gate(scratch: &Scratch, desc_gate: &UnixListener) -> (Child, UnixStream) {
    let close_and_exec = "import os, resource, sys; limit = resource.getrlimit(resource.RLIMIT_NOFILE)[0]; limit = 65536 if limit < 0 else limit; os.closerange(3, limit); os.execv(sys.argv[1], sys.argv[1:])";
    let mut stranger = Command::new("/usr/bin/python3")
        .arg("-I")
        .arg("-c")
        .arg(close_and_exec)
        .arg(scratch.bin.join("claude"))
        .arg("--descendant")
        .env_clear()
        .env("HOME", &scratch.dir)
        .env("PATH", "/usr/bin:/bin")
        .env("FAKE_PIDFILE", scratch.dir.join("stranger.pid"))
        .env("FAKE_GATES", &scratch.gates)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let gate = wait_for("stranger at its gate", Duration::from_secs(10), || {
        if let Ok((stream, _)) = desc_gate.accept() {
            return Some(stream);
        }
        if let Some(status) = stranger.try_wait().expect("observe stranger process") {
            panic!("stranger exited before reaching its gate: {status}");
        }
        None
    });
    (stranger, gate)
}

pub fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key} in {value:?}"))
}

pub fn number(value: &Json) -> u64 {
    value.as_int().unwrap().text().parse().unwrap()
}

pub fn text(value: &Json) -> &str {
    value.as_str().unwrap()
}

pub fn ctl_env(
    scratch: &Scratch,
    steps: &str,
    args: &[String],
    oracle: Option<&Path>,
) -> (Option<i32>, String, String) {
    let (out, err) = (scratch.dir.join("ctl.out"), scratch.dir.join("ctl.err"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"));
    command
        .args(args)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", scratch.bin.display()))
        .env("HOME", &scratch.dir)
        .env("HARFLOW_STATE_ROOT", &scratch.root)
        .env("FAKE_STEPS", steps)
        .env("FAKE_VERSION", "2.1.322")
        .env("FAKE_GATES", &scratch.gates)
        .env("FAKE_LOG", scratch.dir.join("starts.log"))
        .env("FAKE_PIDFILE", scratch.dir.join("desc.pid"))
        .env("FAKE_OUTLOG", scratch.dir.join("stdout.log"))
        .env("FAKE_ERRLOG", scratch.dir.join("stderr.log"))
        .current_dir(&scratch.dir)
        .stdin(Stdio::null())
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap());
    if let Some(path) = oracle {
        command.env("FAKE_ORACLE", path);
    }
    let mut child = command.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(40);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(Instant::now() < end, "harflow-ctl {args:?} did not finish");
        std::thread::sleep(Duration::from_millis(20));
    };
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    (code, read(&out), read(&err))
}

pub fn parse(text: &str) -> Json {
    hf_interfaces::workflow::json_text::parse(text).unwrap_or_else(|e| panic!("{e:?}: {text}"))
}

pub fn task_id(stdout: &str) -> String {
    stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("ctl run omitted the task id: {stdout}"))
        .to_owned()
}

pub fn status(scratch: &Scratch, task: &str) -> Json {
    let args = ["status", task, "--json"].map(String::from);
    let (code, stdout, stderr) = ctl_env(scratch, "", &args, None);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    field(&parse(&stdout), "task").clone()
}

pub fn items(task: &Json) -> Vec<&Json> {
    task.as_object()
        .and_then(|task| task.get("survivors"))
        .and_then(Json::as_object)
        .and_then(|report| report.get("items"))
        .and_then(Json::as_array)
        .map_or(Vec::new(), |items| items.iter().collect())
}

pub fn report(task: &Json) -> Option<&Json> {
    task.as_object()?.get("survivors")
}

pub fn same_identity(json: &Json, expected: &ProcessIdentity) -> bool {
    number(field(json, "pid")) == u64::from(expected.pid())
        && number(field(json, "start_seconds")) == expected.start_seconds()
        && number(field(json, "start_microseconds")) == expected.start_microseconds()
        && text(field(json, "boot_uuid")) == expected.boot_uuid()
}

pub fn item_of<'a>(task: &'a Json, identity: &ProcessIdentity) -> Option<&'a Json> {
    items(task)
        .into_iter()
        .find(|item| same_identity(field(item, "identity"), identity))
}

pub fn reasons(report: &Json) -> Vec<String> {
    field(report, "coverage_reasons")
        .as_array()
        .unwrap()
        .iter()
        .map(|r| text(r).to_owned())
        .collect()
}

/// The report rules every generated report must satisfy for a task of `task_status`.
pub fn assert_contract(report: &Json, task_status: &str) {
    let listed = reasons(report);
    let mut sorted = listed.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(listed, sorted, "reasons are sorted and unique");
    assert!(!listed.is_empty(), "reasons are never empty: {report:?}");
    assert_eq!(text(field(report, "method")), "sampled_ancestry");
    assert_eq!(field(report, "atomic").as_bool(), Some(false));
    assert!(["partial", "unknown"].contains(&text(field(report, "inventory"))));
    let rows = field(report, "items").as_array().unwrap();
    let mut alive = false;
    for row in rows {
        assert_eq!(text(field(row, "basis")), "sampled_ancestry");
        alive |= text(field(row, "state")) == "alive";
    }
    assert_eq!(
        text(field(report, "state")),
        if alive { "present" } else { "unknown" }
    );
    let marker = !field(report, "final_scan").is_null();
    let has = |reason: &str| listed.iter().any(|r| r == reason);
    if marker {
        assert!(has("root_exited_unattributable") && !has("final_scan_not_recorded"));
    }
    if TERMINAL.contains(&task_status) {
        assert!(has("root_exited_unattributable"), "{listed:?}");
        assert!(marker || has("final_scan_not_recorded") || has("evidence_unavailable"));
    } else {
        assert!(!has("final_scan_not_recorded"), "{listed:?}");
    }
}

/// One probe registration, as the probe reported it.
#[derive(Clone, Debug)]
pub struct Registration {
    pub role: String,
    pub pid: u32,
    pub ppid: u32,
    pub lstart: String,
}

pub struct Oracle {
    pub path: PathBuf,
    regs: Arc<Mutex<Vec<(Registration, UnixStream)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Oracle {
    pub fn start(scratch: &Scratch) -> Self {
        let path = scratch.gates.join("oracle");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let regs: Arc<Mutex<Vec<(Registration, UnixStream)>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (store, halt) = (regs.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !halt.load(Ordering::Acquire) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                // A probe that exited at once has already closed its end; the line it wrote is
                // still readable, and these options may be refused for such a socket.
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let value = parse(line.trim());
                let registration = Registration {
                    role: text(field(&value, "role")).to_owned(),
                    pid: u32::try_from(number(field(&value, "pid"))).unwrap(),
                    ppid: u32::try_from(number(field(&value, "ppid"))).unwrap(),
                    lstart: squeeze(text(field(&value, "lstart"))),
                };
                store.lock().unwrap().push((registration, stream));
            }
        });
        Self {
            path,
            regs,
            stop,
            thread: Some(thread),
        }
    }

    pub fn registrations(&self) -> Vec<Registration> {
        self.regs
            .lock()
            .unwrap()
            .iter()
            .map(|(r, _)| r.clone())
            .collect()
    }

    pub fn wait_for(&self, count: usize) -> Vec<Registration> {
        wait_for("probe registrations", Duration::from_secs(20), || {
            let found = self.registrations();
            (found.len() >= count).then_some(found)
        })
    }

    /// Asks every probe to exit.
    pub fn release_all(&self) {
        for (_, stream) in self.regs.lock().unwrap().iter_mut() {
            let _ = stream.write_all(b"exit\n");
        }
    }

    /// Closes the listener and every connection: each probe sees end of file.
    pub fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.regs.lock().unwrap().clear();
        let _ = fs::remove_file(&self.path);
    }
}
impl Drop for Oracle {
    fn drop(&mut self) {
        self.close();
    }
}

/// What this test's own `ps` says about a pid.
pub fn ps_row(pid: u32) -> Option<(u32, u32, String)> {
    let output = Command::new("/bin/ps")
        .args(["-o", "ppid=,pgid=,lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let mut parts = text.split_whitespace();
    let (ppid, pgid) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some((ppid, pgid, parts.collect::<Vec<_>>().join(" ")))
}

pub struct World {
    pub scratch: Scratch,
    pub agent_gate: UnixListener,
}

impl World {
    pub fn new(name: &str) -> Self {
        let scratch = Scratch::new(name);
        let agent_gate = scratch.gate("a");
        Self {
            scratch,
            agent_gate,
        }
    }

    pub fn start(&self, steps: &str, oracle: &Oracle) -> String {
        let (code, stdout, stderr) = ctl_env(
            &self.scratch,
            steps,
            &run_args(&self.scratch, "Run the scripted task."),
            Some(&oracle.path),
        );
        assert_eq!(code, Some(0), "{stdout}{stderr}");
        task_id(&stdout)
    }

    pub fn wait_terminal(&self, task: &str) -> Json {
        wait_for("a terminal task", Duration::from_secs(40), || {
            let current = status(&self.scratch, task);
            TERMINAL
                .contains(&text(field(&current, "status")))
                .then_some(current)
        })
    }
}
