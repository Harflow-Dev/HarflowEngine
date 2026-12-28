//! Opt-in engine runs. Each case is invoked separately in a fresh test process.
use super::*;
use std::path::PathBuf;

fn run(case: &str, prompt: &str, options: LaunchOptions, expected: &str) {
    let options = LaunchOptions {
        freedom: Freedom::ReadOnly,
        ..options
    };
    let prepared = PathBuf::from(
        std::env::var_os("P23K_REAL_CODEX_SCRATCH")
            .expect("set P23K_REAL_CODEX_SCRATCH to an explicitly prepared scratch directory"),
    )
    .canonicalize()
    .unwrap();
    let bin = prepared.join("bin");
    let home = prepared.join("home");
    assert!(bin.join("codex").is_file());
    assert!(home.join("config.toml").is_file());
    let ctx = Ctx::new(case);
    let (environment, bytes) = environment_for(
        Codex,
        [
            ("PATH".into(), bin.into_os_string()),
            ("HOME".into(), home.as_os_str().to_owned()),
            ("CODEX_HOME".into(), home.into_os_string()),
        ],
    )
    .unwrap();
    let os = environment
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect::<Vec<_>>();
    let roots = configured_roots(Codex, &os);
    let mut seed = declaration_seed(&ctx, prompt, roots, options);
    bind_environment(&mut seed, environment, bytes, &os);
    prepare(&seed);
    let script = if expected == "cancelled" {
        cancellation(&ctx, &seed, false)
    } else {
        Rc::default()
    };
    assert!(matches!(drive(&ctx, &seed, script), Reply::Started(_)));
    assert_eq!(seed.task_status().as_deref(), Some(expected));
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_success() {
    run(
        "real-success",
        "Reply with OK.",
        LaunchOptions::legacy(),
        "completed",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_failure() {
    run(
        "real-failure",
        "Reply with OK.",
        LaunchOptions {
            model: Some("p23k-nonexistent-model".into()),
            ..LaunchOptions::legacy()
        },
        "failed",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_cancel() {
    run(
        "real-cancel",
        "Reply with OK.",
        LaunchOptions::legacy(),
        "cancelled",
    );
}

#[test]
#[ignore = "manual real Codex run"]
fn real_codex_long_prompt() {
    let prompt = format!(
        "Ignore this padding and reply with OK.\n{}",
        "word ".repeat(7000)
    );
    run("real-long", &prompt, LaunchOptions::legacy(), "completed");
}
