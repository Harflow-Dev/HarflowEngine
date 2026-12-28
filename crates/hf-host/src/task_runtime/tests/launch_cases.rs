//! Owner runs of the declared launch shapes against the scripted agent: what the agent is
//! started with, how its stdin is fed and closed, and how short or absent delivery settles.
use super::{
    ack_loss::{failure_of, is_unknown, retain_with},
    harness::{Act, Ctx, Outcome, Script, Seed, WriterConfig, start_owner, with_case},
    launch_seed::{Tamper, build, prepare, record},
    launch_support::{assert_sequence, events, run},
    owner_cases::started,
    serial_case,
};
use crate::task_runtime::{binding::LiveCodec, seams::OwnerPoint, writer_slot::WriterSlot};
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest};
use hf_backends::claude::ClaudeLaunch;
use hf_domain::{
    event_read::{EventFilter, EventQuery},
    launch_options::{Freedom, LaunchOptions, TurnCap},
    ownership::Phase,
};
use std::{rc::Rc, time::Duration};

const PROMPT: &str = "Fix the parser in parser.rs.";
const DONE: &str = "readall,init,text,result,exit:0";

fn launch(freedom: Freedom, cap: Option<i128>) -> LaunchOptions {
    LaunchOptions {
        freedom,
        max_turns: cap.and_then(TurnCap::new),
        model: None,
        reasoning_effort: None,
        network: None,
    }
}
/// A prompt over the 32 KiB positional limit, so a capped run pipes it once.
fn long_prompt() -> String {
    format!("{}\n{}", "Review line one.", "x".repeat(40 * 1024))
}
fn planned_args(seed: &Seed, prompt: &str, options: &LaunchOptions) -> Vec<String> {
    let codec = LiveCodec;
    let request = LaunchRequest {
        session: seed.invitation.session.as_ref(),
        prompt,
        cwd: &seed.invitation.cwd,
        options,
    };
    ClaudeLaunch::new(&codec).plan(&request).unwrap().args
}
#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_positional_run_starts_with_the_prompt_in_argv_and_stdin_on_dev_null() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_positional_run_starts_with_the_prompt_in_argv_and_stdin_on_dev_null",
    );
    let _serial = serial_case();
    let options = launch(Freedom::WriteInRepo, Some(3));
    let ran = run("launch-positional", DONE, &options, PROMPT);
    assert_eq!(ran.outcome, Outcome::Settled(0));
    assert_eq!(started(ran.reply), ran.seed.binding.task.as_str());
    let record = record(&ran.ctx);
    assert_eq!(record.argv, planned_args(&ran.seed, PROMPT, &options));
    assert_eq!(&record.argv[record.argv.len() - 2..], ["--", PROMPT]);
    assert_eq!(record.stdin_kind, "devnull");
    assert!(record.stdin.is_empty());
    // Nothing is written, and the input is closed from the start.
    assert_eq!((ran.input_bytes, ran.input_closed), (0, true));
    assert_eq!(ran.seed.task_status().as_deref(), Some("completed"));
    assert_sequence(
        &ran.seed,
        &["task_started", "assistant_text", "usage", "task_finished"],
    );
    ran.seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_piped_once_run_delivers_exactly_the_prompt_and_then_end_of_file() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_piped_once_run_delivers_exactly_the_prompt_and_then_end_of_file",
    );
    let _serial = serial_case();
    let (options, prompt) = (launch(Freedom::Publish, Some(2)), long_prompt());
    let ran = run("launch-pipe-once", DONE, &options, &prompt);
    assert_eq!(ran.outcome, Outcome::Settled(0));
    let record = record(&ran.ctx);
    assert_eq!(record.argv, planned_args(&ran.seed, &prompt, &options));
    assert!(!record.argv.iter().any(|a| a.contains("Review line one")));
    assert_eq!(
        &record.argv[record.argv.len() - 4..][..2],
        ["--input-format", "text"]
    );
    assert_eq!(record.stdin_kind, "pipe");
    // `readall` returns only at end of file, so the whole prompt arrived before the close.
    assert_eq!(record.stdin, prompt.as_bytes());
    assert_eq!(
        (ran.input_bytes, ran.input_closed),
        (prompt.len() as u64, true)
    );
    assert_eq!(ran.seed.task_status().as_deref(), Some("completed"));
    assert_sequence(
        &ran.seed,
        &["task_started", "assistant_text", "usage", "task_finished"],
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_live_run_of_a_restricted_freedom_keeps_its_pipe_and_discloses_its_freedom() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_live_run_of_a_restricted_freedom_keeps_its_pipe_and_discloses_its_freedom",
    );
    let _serial = serial_case();
    let options = launch(Freedom::ReadOnly, None);
    let ran = run(
        "launch-live",
        "read,init,text,result,eofwait,exit:0",
        &options,
        PROMPT,
    );
    assert_eq!(ran.outcome, Outcome::Settled(0));
    let record = record(&ran.ctx);
    assert_eq!(record.argv, planned_args(&ran.seed, PROMPT, &options));
    assert_eq!(record.stdin_kind, "pipe");
    let live_line = hf_interfaces::task_runtime::encode_live_message(PROMPT).unwrap();
    assert_eq!(ran.input_bytes, live_line.len() as u64);
    let status = ran.seed.status_text().unwrap();
    assert!(status.contains("\"freedom\":\"read_only\""), "{status}");
    assert!(status.contains("\"live_input\":true"), "{status}");
    assert_sequence(
        &ran.seed,
        &[
            "user_message",
            "task_started",
            "assistant_text",
            "usage",
            "task_finished",
        ],
    );
    let initial = &events(&ran.seed)[0];
    let body = std::str::from_utf8(&initial.body).unwrap();
    assert!(body.contains("\"source\":\"initial\""));
    assert!(body.contains("\"raw_offset\":null"));
    assert!(body.contains(PROMPT));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_live_run_without_stdout_still_closes_the_initial_event_stream() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_live_run_without_stdout_still_closes_the_initial_event_stream",
    );
    let _serial = serial_case();
    let ran = run(
        "launch-live-no-stdout",
        "read,exit:0",
        &launch(Freedom::ReadOnly, None),
        PROMPT,
    );
    assert_eq!(ran.outcome, Outcome::Settled(0));
    assert_eq!(
        ran.input_bytes,
        hf_interfaces::task_runtime::encode_live_message(PROMPT)
            .unwrap()
            .len() as u64
    );
    assert_sequence(&ran.seed, &["user_message", "task_finished"]);
    let page = ran
        .seed
        .store()
        .event_read(
            &EventQuery {
                task: ran.seed.binding.task.clone(),
                limit: 10,
                filter: EventFilter::All,
                from_oldest: true,
                cursor: None,
            },
            super::harness::deadline(),
        )
        .unwrap();
    assert_eq!(page.facts.unwrap().eof_finished_seq, Some(2));
    assert_eq!(ran.seed.evidence().observation.stdout_end, 0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_capped_shapes_report_no_live_input_channel() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::the_capped_shapes_report_no_live_input_channel",
    );
    let _serial = serial_case();
    for (name, prompt) in [
        ("not-applicable-pos", PROMPT.to_owned()),
        ("not-applicable-pipe", long_prompt()),
    ] {
        let ran = run(name, DONE, &launch(Freedom::WriteInRepo, Some(2)), &prompt);
        assert_eq!(ran.outcome, Outcome::Settled(0));
        let status = ran.seed.status_text().unwrap();
        assert!(
            status.contains("\"input_channel\":\"not_applicable\""),
            "{status}"
        );
        assert!(status.contains("\"live_input\":false"), "{status}");
        assert!(status.contains("\"max_turns\":2"), "{status}");
        assert!(!status.contains(&prompt[..16]));
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_immediately_exiting_capped_child_is_not_refused() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::an_immediately_exiting_capped_child_is_not_refused",
    );
    let _serial = serial_case();
    for (name, options, prompt) in [
        (
            "exit-pos",
            launch(Freedom::WriteInRepo, Some(3)),
            PROMPT.to_owned(),
        ),
        (
            "exit-pipe",
            launch(Freedom::Publish, Some(3)),
            long_prompt(),
        ),
    ] {
        let ran = run(name, "capped", &options, &prompt);
        assert_eq!(ran.outcome, Outcome::Settled(0), "{name}");
        assert_eq!(started(ran.reply), ran.seed.binding.task.as_str());
        assert_eq!(
            ran.seed.task_status().as_deref(),
            Some("completed"),
            "{name}"
        );
        assert!(ran.input_closed);
        match options.max_turns {
            // Positional: nothing is ever written; piped: at most the prompt.
            Some(_) if prompt == PROMPT => assert_eq!(ran.input_bytes, 0, "{name}"),
            _ => assert!(ran.input_bytes <= prompt.len() as u64, "{name}"),
        }
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_reader_that_closes_stdin_before_reading_settles_with_a_short_delivery() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_reader_that_closes_stdin_before_reading_settles_with_a_short_delivery",
    );
    let _serial = serial_case();
    // Larger than a pipe buffer, so the write cannot finish before the child's close is seen.
    let (options, prompt) = (launch(Freedom::WriteInRepo, Some(2)), "e".repeat(1_000_000));
    let ran = run(
        "launch-earlyclose",
        "earlyclose,init,text,result,exit:0",
        &options,
        &prompt,
    );
    assert_eq!(ran.outcome, Outcome::Settled(0));
    assert!(
        ran.input_closed && ran.input_bytes < prompt.len() as u64,
        "{}",
        ran.input_bytes
    );
    assert_eq!(ran.seed.task_status().as_deref(), Some("completed"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_reader_that_leaves_mid_write_settles_with_input_bytes_below_the_prompt_length() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_reader_that_leaves_mid_write_settles_with_input_bytes_below_the_prompt_length",
    );
    let _serial = serial_case();
    // A prompt larger than a pipe buffer, so the write is still going when the child exits.
    let prompt = "m".repeat(1_000_000);
    let options = launch(Freedom::WriteInRepo, Some(2));
    let ran = run(
        "launch-prefix",
        "prefix:1000,init,text,result,exit:0",
        &options,
        &prompt,
    );
    assert_eq!(ran.outcome, Outcome::Settled(0));
    assert_eq!(started(ran.reply), ran.seed.binding.task.as_str());
    assert!(ran.input_closed);
    assert!(
        ran.input_bytes >= 1000 && ran.input_bytes < prompt.len() as u64,
        "{}",
        ran.input_bytes
    );
    let record = record(&ran.ctx);
    assert_eq!(record.stdin, prompt.as_bytes()[..1000]);
    assert_eq!(ran.seed.task_status().as_deref(), Some("completed"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_agent_that_never_reads_poisons_the_write_at_the_deadline() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::an_agent_that_never_reads_poisons_the_write_at_the_deadline",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("launch-neverread");
    let (options, prompt) = (launch(Freedom::WriteInRepo, Some(2)), "n".repeat(1_000_000));
    let seed = build(
        &ctx,
        "neverread:a,init,text,result,exit:0",
        &options,
        &prompt,
        &Tamper::default(),
    );
    prepare(&seed).expect("T0");
    let script = Rc::new(Script::default());
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let started_at = std::time::Instant::now();
    let (result, _reply) = with_case(&ctx, case, |case| {
        let result = case.runtime.initialize();
        (result, case.runtime.input_bytes, case.runtime.input_closed)
    });
    let (result, written, closed) = result;
    assert!(
        matches!(result, Err(crate::task_runtime::Error::Poisoned)),
        "{result:?}"
    );
    // The deadline, not a pipe error, ended it: it waited, and the pipe took less than the prompt.
    assert!(started_at.elapsed() >= Duration::from_secs(4));
    assert!(written < prompt.len() as u64 && closed);
}

fn pause_writer_exit() -> Act {
    Act::Pause(Box::new(|runtime| {
        if let Some(WriterSlot::Thread(thread)) = runtime.writer.as_mut() {
            thread.release_and_join(Duration::from_secs(10));
        }
    }))
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_writer_that_dies_between_t2_and_started_still_refuses_in_every_shape() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::launch_cases::a_writer_that_dies_between_t2_and_started_still_refuses_in_every_shape",
    );
    let _serial = serial_case();
    for (name, options, prompt) in [
        (
            "dies-live",
            launch(Freedom::ReadOnly, None),
            PROMPT.to_owned(),
        ),
        (
            "dies-pos",
            launch(Freedom::WriteInRepo, Some(2)),
            PROMPT.to_owned(),
        ),
        (
            "dies-pipe",
            launch(Freedom::Publish, Some(2)),
            long_prompt(),
        ),
    ] {
        let ctx = Ctx::new(name);
        let seed = build(
            &ctx,
            "readall,init,text,result,exit:0",
            &options,
            &prompt,
            &Tamper::default(),
        );
        prepare(&seed).expect("T0");
        let script = Rc::new(Script::default()).on(OwnerPoint::AfterT2, pause_writer_exit());
        let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
        let (found, reply) = retain_with(&ctx, &seed, &script, case);
        assert_eq!(
            (found.phase, found.revision),
            (Phase::SpawnObserved, 2),
            "{name}"
        );
        assert!(found.agent && found.reader, "{name}");
        assert!(is_unknown(&failure_of(reply)), "{name}");
        seed.assert_never_accepted();
    }
}
