//! Opt-in engine runs. Each case is invoked separately in a fresh test process.
use super::*;
use crate::task_runtime::seams;
use hf_domain::launch_options::ReasoningEffort;
use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};

const LIMIT: Duration = Duration::from_secs(180);
const OFFLINE_DELAY: Duration = Duration::from_secs(15);
const MODEL: &str = "gpt-6.1-terra";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cancel {
    Marker,
    Offline,
    Deadline,
}

struct WorkingDirectory(PathBuf);

impl WorkingDirectory {
    fn enter(path: &Path) -> Self {
        let previous = env::current_dir().unwrap();
        env::set_current_dir(path).unwrap();
        Self(previous)
    }
}

impl Drop for WorkingDirectory {
    fn drop(&mut self) {
        env::set_current_dir(&self.0).unwrap();
    }
}

fn seed_real(ctx: &Ctx, prompt: &str, options: LaunchOptions, offline: bool) -> Seed {
    let prepared = PathBuf::from(
        env::var_os("P23K_REAL_CODEX_SCRATCH")
            .expect("set P23K_REAL_CODEX_SCRATCH to an explicitly prepared scratch directory"),
    )
    .canonicalize()
    .unwrap();
    let bin = prepared.join("bin");
    let home = prepared.join("home");
    assert!(bin.join("codex").is_file());
    assert!(home.join("config.toml").is_file());
    let mut values = vec![
        (
            "PATH".into(),
            env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap(),
        ),
        ("HOME".into(), home.as_os_str().to_owned()),
        ("CODEX_HOME".into(), home.into_os_string()),
    ];
    if offline {
        values.extend(
            ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]
                .map(|name| (name.into(), "http://127.0.0.1:9".into())),
        );
    }
    let (environment, bytes) = environment_for(Codex, values).unwrap();
    let os = environment
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect::<Vec<_>>();
    let roots = configured_roots(Codex, &os);
    assert!(roots.is_empty(), "the prepared home adds writable roots");
    let mut seed = declaration_seed(ctx, prompt, roots, options);
    bind_environment(&mut seed, environment, bytes, &os);
    prepare(&seed);
    seed
}

/// Prints the captured streams when dropped, so a panic during the run keeps its evidence.
struct Streams<'a>(&'a Seed);

impl Drop for Streams<'_> {
    fn drop(&mut self) {
        for stream in ["stdout.raw", "stderr.raw"] {
            let path = super::super::burst_cases::raw_file(self.0, stream);
            match fs::read(path) {
                Ok(bytes) => eprintln!("{stream}:\n{}", String::from_utf8_lossy(&bytes)),
                Err(error) => eprintln!("{stream}: {error}"),
            }
        }
    }
}

fn cancel_script(
    seed: &Seed,
    marker: PathBuf,
    cancel: Option<Cancel>,
) -> (Rc<Script>, Rc<Cell<Option<Cancel>>>) {
    let reason = Rc::new(Cell::new(None));
    let observed = reason.clone();
    let end = Instant::now() + LIMIT;
    let first_poll = Cell::new(None);
    let script = cancellation(seed, move || {
        let now = Instant::now();
        let first = first_poll.get().unwrap_or_else(|| {
            first_poll.set(Some(now));
            now
        });
        let trigger = if now >= end {
            Some(Cancel::Deadline)
        } else {
            cancel.filter(|trigger| match trigger {
                Cancel::Marker => marker.is_file(),
                Cancel::Offline => now.duration_since(first) >= OFFLINE_DELAY,
                Cancel::Deadline => false,
            })
        };
        observed.set(trigger);
        trigger.is_some()
    });
    (script, reason)
}

fn run(
    ctx: &Ctx,
    prompt: &str,
    freedom: Freedom,
    model: &str,
    cancel: Option<Cancel>,
    expected: &str,
) {
    let _serial = serial_case();
    let cwd = ctx.dir.join("work");
    fs::create_dir(&cwd).unwrap();
    // The macOS spawn adapter inherits the owner process working directory.
    let _cwd = WorkingDirectory::enter(&cwd);
    let options = LaunchOptions {
        freedom,
        model: Some(model.into()),
        reasoning_effort: Some(ReasoningEffort::Low),
        ..LaunchOptions::legacy()
    };
    let seed = seed_real(ctx, prompt, options, cancel == Some(Cancel::Offline));
    let (script, reason) = cancel_script(&seed, cwd.join("started"), cancel);
    let _retained = seams::install_owner_retained(Rc::new(|_| {
        std::panic::resume_unwind(Box::new(super::super::harness::Retained));
    }));
    let case = start_owner(ctx, &seed, &WriterConfig::default(), &script, None);
    let ((outcome, status), reply) = with_case(ctx, case, |case| {
        let streams = Streams(&seed);
        let outcome = drive_case(&mut case.runtime);
        drop(streams);
        let status = seed.task_status();
        eprintln!("Final status: {status:?}");
        eprintln!("Persisted status: {:?}", seed.status_text());
        (outcome, status)
    });
    assert_ne!(
        reason.get(),
        Some(Cancel::Deadline),
        "real Codex run reached the 180-second limit and cancellation was requested"
    );
    assert_eq!(reason.get(), cancel);
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(reply, Some(Ok(Reply::Started(_)))), "{reply:?}");
    assert_eq!(status.as_deref(), Some(expected));
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_success() {
    run(
        &Ctx::new("real-success"),
        "Reply with OK.",
        Freedom::ReadOnly,
        MODEL,
        None,
        "completed",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_long_prompt_writes_a_file() {
    let ctx = Ctx::new("real-long");
    let prompt = format!(
        "{}\nIgnore the padding above. Create note.txt in the working directory containing exactly `one` (no newline).",
        "padding ".repeat(4200)
    );
    run(
        &ctx,
        &prompt,
        Freedom::WriteInRepo,
        MODEL,
        None,
        "completed",
    );
    assert_eq!(fs::read(ctx.dir.join("work/note.txt")).unwrap(), b"one");
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_unknown_model() {
    run(
        &Ctx::new("real-unknown-model"),
        "Reply with OK.",
        Freedom::ReadOnly,
        "p23k-nonexistent-model",
        None,
        "failed",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_cancel_during_a_command() {
    run(
        &Ctx::new("real-command"),
        "Run exactly one shell command in the working directory: touch started; sleep 61.7",
        Freedom::WriteInRepo,
        MODEL,
        Some(Cancel::Marker),
        "cancelled",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_offline_cancel() {
    run(
        &Ctx::new("real-offline"),
        "Reply with OK.",
        Freedom::ReadOnly,
        MODEL,
        Some(Cancel::Offline),
        "cancelled",
    );
}
