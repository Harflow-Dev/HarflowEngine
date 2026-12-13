//! The recording, the scratch repository and one step run as the agent's child or directly.
use super::{OTHER, normalize::quote, support::Scratch};
use hf_domain::workflow::json::Json;
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::Command,
};

pub fn get<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or(&Json::Null)
}
pub fn text<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    get(value, key).as_str()
}
pub fn items<'a>(value: &'a Json, key: &str) -> &'a [Json] {
    get(value, key).as_array().map_or(&[], Vec::as_slice)
}
pub fn parse(source: &str) -> Json {
    let limits = Limits {
        max_bytes: usize::MAX,
        max_depth: 4096,
    };
    parse_with(source, limits).expect("valid JSON")
}
pub fn fixture() -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/register_p01/ctl.json");
    parse(&fs::read_to_string(path).expect("fixture is readable"))
}

pub fn make_files(repo: &Path, work: &Path, files: &Json) {
    let Some(map) = files.as_object() else { return };
    for (name, body) in map.iter() {
        let path = repo.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match body.as_array().map(Vec::as_slice) {
            Some([kind, rest @ ..]) => match kind.as_str().unwrap() {
                "dir" => fs::create_dir_all(&path).unwrap(),
                "fifo" => {
                    let status = Command::new("/usr/bin/mkfifo").arg(&path).status().unwrap();
                    assert!(status.success());
                }
                "symlink" => {
                    let target = rest[0]
                        .as_str()
                        .unwrap()
                        .replace("{work}", work.to_str().unwrap());
                    std::os::unix::fs::symlink(target, &path).unwrap();
                }
                other => panic!("unknown file kind {other}"),
            },
            _ => fs::write(&path, body.as_str().unwrap()).unwrap(),
        }
    }
    fs::write(work.join("outside.txt"), "outside").unwrap();
}

pub struct Ran {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

pub struct World<'a> {
    pub scratch: &'a Scratch,
    pub repo: String,
    pub task: String,
    pub link: Option<UnixStream>,
}

impl World<'_> {
    pub fn substitute(&self, value: &str) -> String {
        value
            .replace("{repo}", &self.repo)
            .replace("{work}", self.scratch.dir.to_str().unwrap())
            .replace("{task}", &self.task)
            .replace("{other}", OTHER)
    }

    pub fn environment(&self, step: &Json) -> Vec<(String, String)> {
        let mut env = vec![
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            (
                "HOME".to_owned(),
                self.scratch.dir.to_str().unwrap().to_owned(),
            ),
            (
                "HARFLOW_STATE_ROOT".to_owned(),
                self.scratch.root.to_str().unwrap().to_owned(),
            ),
        ];
        let marker = text(step, "marker").unwrap_or("none");
        let named: &[(&str, &str)] = match marker {
            "none" => &[],
            "match" => &[("HARFLOW_TASK_ID", "{task}")],
            "legacy" => &[("PB_TASK_ID", "{task}"), ("HARFLOW_TASK_ID", "{task}")],
            "mismatch" => &[("HARFLOW_TASK_ID", "{other}")],
            "root" => &[("HARFLOW_ROOT_TASK_ID", "{task}")],
            "root-mismatch" => &[("HARFLOW_ROOT_TASK_ID", "{other}")],
            "conflict" => &[("HARFLOW_TASK_ID", "{task}"), ("PB_TASK_ID", "{other}")],
            "empty-id" => &[("HARFLOW_TASK_ID", "")],
            "bad-id" => &[("HARFLOW_TASK_ID", "not an id")],
            "bad-depth" => &[("HARFLOW_DEPTH", "x")],
            "empty-depth" => &[("PB_DEPTH", "")],
            "depth-only" => &[("HARFLOW_DEPTH", "1")],
            other => panic!("unknown marker {other}"),
        };
        env.extend(
            named
                .iter()
                .map(|(k, v)| ((*k).to_owned(), self.substitute(v))),
        );
        if let Some(extra) = get(step, "env").as_object() {
            for (key, value) in extra.iter() {
                env.push((key.to_string(), self.substitute(value.as_str().unwrap())));
            }
        }
        env
    }

    pub fn run(&mut self, step: &Json) -> Ran {
        let argv: Vec<String> = items(step, "argv")
            .iter()
            .map(|arg| self.substitute(arg.as_str().unwrap()))
            .collect();
        let env = self.environment(step);
        let through_agent = matches!(get(step, "wrapper"), Json::Bool(true));
        if let (true, Some(link)) = (through_agent, self.link.as_mut()) {
            let command: Vec<String> =
                std::iter::once(env!("CARGO_BIN_EXE_harflow-ctl").to_owned())
                    .chain(argv)
                    .map(|arg| quote(&arg))
                    .collect();
            let env: Vec<String> = env
                .iter()
                .map(|(k, v)| format!("{}:{}", quote(k), quote(v)))
                .collect();
            let request = format!(
                "{{\"cmd\":[{}],\"env\":{{{}}},\"cwd\":{}}}\n",
                command.join(","),
                env.join(","),
                quote(&self.repo)
            );
            link.write_all(request.as_bytes()).unwrap();
            let mut line = Vec::new();
            let mut byte = [0u8; 1];
            while link.read_exact(&mut byte).is_ok() && byte[0] != b'\n' {
                line.push(byte[0]);
            }
            let reply = parse(&String::from_utf8(line).unwrap());
            let exit = match get(&reply, "rc") {
                Json::Int(value) => i32::try_from(value.to_i64().unwrap()).unwrap(),
                other => panic!("no exit code in {other:?}"),
            };
            return Ran {
                exit,
                stdout: text(&reply, "out").unwrap().to_owned(),
                stderr: text(&reply, "err").unwrap().to_owned(),
            };
        }
        let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
            .args(&argv)
            .env_clear()
            .envs(env)
            .current_dir(&self.repo)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        Ran {
            exit: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    pub fn generalize(&self, value: &str) -> String {
        let text = value
            .replace(&self.repo, "{repo}")
            .replace(self.scratch.dir.to_str().unwrap(), "{work}");
        text.replace(&self.task, "{task}")
    }
}
