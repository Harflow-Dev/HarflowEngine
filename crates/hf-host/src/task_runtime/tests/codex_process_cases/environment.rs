use super::Ctx;
use std::{fs, process::Command, sync::OnceLock};

const EXPECTED: [&str; 4] = ["CODEX_HOME", "HOME", "LC_ALL", "PATH"];

fn launcher_additions() -> &'static [String] {
    static ADDITIONS: OnceLock<Vec<String>> = OnceLock::new();
    ADDITIONS.get_or_init(|| {
        let output = Command::new("/usr/bin/python3")
            .args([
                "-IS",
                "-c",
                "import os; print(*sorted(os.environ), sep='\\n')",
            ])
            .env_clear()
            .env("LC_ALL", "C")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "Python launcher environment probe failed"
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter(|name| !matches!(*name, "LC_ALL" | "PATH"))
            .map(|name| {
                assert!(!EXPECTED.contains(&name));
                assert!(!matches!(
                    name,
                    "OPENAI_API_KEY" | "HARFLOW_TASK_ID" | "UNLISTED"
                ));
                name.to_owned()
            })
            .collect()
    })
}

pub(super) fn assert_environment(ctx: &Ctx, mode: &str) {
    let launcher = launcher_additions();
    let recorded = fs::read_to_string(ctx.fake.bin.join(format!("{mode}.env"))).unwrap();
    let names: Vec<_> = recorded
        .lines()
        .filter(|name| !launcher.iter().any(|addition| addition.as_str() == *name))
        .collect();
    assert_eq!(names, EXPECTED);
}
