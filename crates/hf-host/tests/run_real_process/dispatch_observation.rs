use super::*;
use std::process::{Child, Command, Stdio};

fn spawn_public_cli(scratch: &Scratch, steps: &str, args: &[String]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn try_recorded_processes(root: &Path) -> Option<Vec<ProcessIdentity>> {
    let deadline = Instant::now() + Duration::from_millis(500);
    let store = match Store::open_with(
        root,
        Limits::default(),
        deadline,
        hf_platform::lease::shared(),
        hf_host::task_runtime::store_options::suppressed(),
    ) {
        Ok(store) => store,
        Err(hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded) => return None,
        Err(error) => panic!("retained-process store read failed: {error:?}"),
    };
    match store.retained_runtime_processes(8, deadline) {
        Ok(processes) => Some(processes),
        Err(hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded) => None,
        Err(error) => panic!("retained-process query failed: {error:?}"),
    }
}

fn wait_recorded_processes(root: &Path, expected: usize) -> Vec<ProcessIdentity> {
    wait_for(
        "settled retained process inventory",
        Duration::from_secs(20),
        || try_recorded_processes(root).filter(|processes| processes.len() == expected),
    )
}

fn run_public_cli(scratch: &Scratch, steps: &str, args: &[String]) -> (ProcessIdentity, String) {
    let child = spawn_public_cli(scratch, steps, args);
    let identity = wait_for("public ctl generation", Duration::from_secs(5), || {
        MacIdentity.identity(child.id())
    });
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (identity, String::from_utf8(output.stdout).unwrap())
}

fn process_start(identity: &ProcessIdentity) -> String {
    let seconds = i64::try_from(identity.start_seconds()).unwrap();
    let (year, month, day) = hf_domain::timestamp::civil_from_days(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:06}+00:00",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60,
        identity.start_microseconds()
    )
}

fn run_task_id(stdout: &str) -> String {
    stdout
        .split("\"task_id\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no task id in {stdout}"))
        .to_owned()
}

fn object_field<'a>(document: &'a str, key: &str) -> &'a str {
    let marker = format!("\"{key}\"");
    let key_at = document
        .find(&marker)
        .unwrap_or_else(|| panic!("missing {key} in {document}"));
    let start = document[key_at + marker.len()..]
        .find('{')
        .map(|offset| key_at + marker.len() + offset)
        .unwrap_or_else(|| panic!("{key} is not an object in {document}"));
    let bytes = document.as_bytes();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (offset, byte) in bytes[start..].iter().copied().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &document[start..start + offset + 1];
                }
            }
            _ => {}
        }
    }
    panic!("unterminated {key} object in {document}")
}

fn number_field(object: &str, key: &str) -> u32 {
    let marker = format!("\"{key}\"");
    let tail = object
        .find(&marker)
        .map(|at| &object[at + marker.len()..])
        .unwrap_or_else(|| panic!("missing {key} in {object}"));
    tail.split_once(':')
        .unwrap()
        .1
        .trim_start()
        .split(|ch: char| !ch.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn string_field<'a>(object: &'a str, key: &str) -> &'a str {
    let marker = format!("\"{key}\"");
    let tail = object
        .find(&marker)
        .map(|at| &object[at + marker.len()..])
        .unwrap_or_else(|| panic!("missing {key} in {object}"));
    let value = tail.split_once(':').unwrap().1.trim_start();
    let value = value.strip_prefix('"').unwrap();
    value.split('"').next().unwrap()
}

fn assert_identity(document: &str, key: &str, expected: &ProcessIdentity) {
    let observed = object_field(document, key);
    assert_eq!(number_field(observed, "pid"), expected.pid(), "{document}");
    assert_eq!(
        string_field(observed, "start_time"),
        process_start(expected),
        "{document}"
    );
}

fn assert_post_dispatch_status(
    scratch: &Scratch,
    task: &str,
    dispatcher: &ProcessIdentity,
    parent: &ProcessIdentity,
) {
    let args = vec![
        "status".into(),
        task.into(),
        "--observer-parent".into(),
        "--json".into(),
    ];
    let (server, status) = run_public_cli(scratch, "", &args);
    let task_view = status
        .split("\"task\": {")
        .nth(1)
        .unwrap_or_else(|| panic!("missing status task in {status}"));
    assert!(task_view.contains("\"status\": \"running\""), "{status}");
    assert!(
        task_view.contains("\"output_capture\": \"live\""),
        "{status}"
    );
    assert_identity(task_view, "dispatch_origin", dispatcher);
    assert_identity(task_view, "responding_server", &server);
    assert_ne!(*dispatcher, server);
    assert!(
        task_view.contains("\"observation_mode\": \"recovered\""),
        "{status}"
    );
    assert!(
        task_view.contains("\"dispatch_origin_state\": \"dead\""),
        "{status}"
    );
    assert_identity(task_view, "observing_process", parent);
}

fn assert_post_dispatch_batch(scratch: &Scratch, task: &str, dispatcher: &ProcessIdentity) {
    let args = vec![
        "status-batch".into(),
        "--task-ids".into(),
        task.into(),
        "--observer-parent".into(),
        "--json".into(),
    ];
    let (server, batch) = run_public_cli(scratch, "", &args);
    assert_identity(&batch, "dispatch_origin", dispatcher);
    assert_identity(&batch, "responding_server", &server);
    assert_ne!(*dispatcher, server);
    assert!(batch.contains("\"status\": \"running\""), "{batch}");
    assert!(batch.contains("\"output_capture\": \"live\""), "{batch}");
    assert!(
        batch.contains("\"dispatch_origin_state\": \"dead\""),
        "{batch}"
    );
}

fn launch_gated_task(
    scratch: &Scratch,
    guard: &mut Guard<'_>,
) -> (ProcessIdentity, String, Vec<ProcessIdentity>) {
    let launch = spawn_public_cli(
        scratch,
        "read,init,gate:a,result,eofwait,exit:0",
        &run_args(scratch, "Observe a post-dispatch task."),
    );
    let dispatcher = wait_for(
        "the original dispatcher identity",
        Duration::from_secs(5),
        || MacIdentity.identity(launch.id()),
    );
    guard.observe(dispatcher.clone());
    let output = launch.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let task = run_task_id(&String::from_utf8(output.stdout).unwrap());

    guard.await_gate(Duration::from_secs(20));
    let processes = wait_recorded_processes(&scratch.root, 2);
    processes
        .iter()
        .cloned()
        .for_each(|identity| guard.observe(identity));
    assert_eq!(processes.len(), 2, "owner and fake agent: {processes:?}");
    let (owner, agent) = identify(scratch, &processes);
    guard.observe(writer_of(&owner, &agent));
    guard.unidentified = false;
    assert!(
        processes.iter().all(alive),
        "the live owner and agent remain gated"
    );
    (dispatcher, task, processes)
}

fn complete_gated_task(scratch: &Scratch, task: &str, guard: &mut Guard<'_>) {
    guard.release_gate();
    let completed = wait_for("natural fake completion", Duration::from_secs(30), || {
        let (code, text, _) = ctl(scratch, "", &["status", task, "--json"]);
        (code == Some(0) && text.contains("\"status\": \"completed\"")).then_some(text)
    });
    assert!(completed.contains("\"exit_code\": 0"), "{completed}");
    assert_private_and_lossless(scratch);
    let report = guard.finish(Duration::from_secs(10));
    assert!(
        report.killed.is_empty() && report.kept.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.exited.len(), 4);
}

#[test]
fn released_dispatcher_remains_distinct_from_the_live_owner_and_later_responders() {
    let scratch = Scratch::new("dispatch-observation");
    let gate = scratch.gate("a");
    let mut guard = Guard::new(&scratch, &gate);
    let (dispatcher, task, processes) = launch_gated_task(&scratch, &mut guard);
    let parent = MacIdentity.identity(std::process::id()).unwrap();
    assert_post_dispatch_status(&scratch, &task, &dispatcher, &parent);
    assert_post_dispatch_batch(&scratch, &task, &dispatcher);
    assert_eq!(wait_recorded_processes(&scratch.root, 2), processes);
    assert_eq!(
        fs::read_to_string(scratch.dir.join("starts.log"))
            .unwrap()
            .lines()
            .count(),
        1,
        "the read requests do not replay the agent"
    );
    complete_gated_task(&scratch, &task, &mut guard);
}
