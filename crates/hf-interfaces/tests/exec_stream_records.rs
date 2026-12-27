use hf_domain::stream_observation::{
    DiagnosticSource, FailureDiagnostic, JsonText, ResultClass, StreamAccumulator, StreamRecord,
    TerminalResult, Usage,
};

fn terminal(subtype: &str, is_error: bool, class: ResultClass) -> TerminalResult {
    TerminalResult {
        subtype: subtype.into(),
        is_error,
        class,
    }
}

fn seeded() -> StreamAccumulator {
    let prior = terminal("prior", true, ResultClass::Error);
    let mut acc = StreamAccumulator {
        latest_result: Some(prior.clone()),
        terminal: Some(prior),
        turn_open: true,
        result_count: 9,
        summary: Some("prior summary".into()),
        usage: Some(Usage {
            tokens: [("input_tokens".into(), 11)].into(),
            other: [("old".into(), JsonText("false".into()))].into(),
        }),
        ..StreamAccumulator::default()
    };
    acc.apply(StreamRecord::Diagnostic(FailureDiagnostic {
        category: "usage_limit",
        reason: "quota",
        source: DiagnosticSource::Stderr,
        reset_at: None,
    }));
    acc
}

#[test]
fn final_message_replaces_summary_including_empty_text() {
    let mut acc = seeded();
    let mut expected = acc.clone();
    expected.summary = Some(String::new());
    expected.saw_final_message = true;
    acc.apply(StreamRecord::FinalMessage(String::new()));
    assert_eq!(acc, expected);
}

#[test]
fn completed_turn_keeps_then_replaces_usage_and_saturates() {
    let mut acc = seeded();
    let mut expected = acc.clone();
    expected.num_turns = Some(1);
    expected.terminal = Some(terminal("turn.completed", false, ResultClass::Success));
    acc.apply(StreamRecord::TurnCompleted { usage: None });
    assert_eq!(acc, expected);

    acc.num_turns = Some(u64::MAX);
    expected.num_turns = Some(u64::MAX);
    expected.usage = Some(Usage::default());
    acc.apply(StreamRecord::TurnCompleted {
        usage: Some(Usage::default()),
    });
    assert_eq!(acc, expected);
}

#[test]
fn run_failure_replaces_terminal_and_error_survives_a_completed_turn() {
    let mut acc = seeded();
    let mut expected = acc.clone();
    expected.is_error = Some(true);
    expected.terminal = Some(terminal(&"é".repeat(100), true, ResultClass::Error));
    acc.apply(StreamRecord::RunFailed {
        subtype: format!("{}.failed", "é".repeat(101)),
    });
    assert_eq!(acc, expected);

    expected.terminal = Some(terminal("turn.completed", false, ResultClass::Success));
    expected.num_turns = Some(1);
    acc.apply(StreamRecord::TurnCompleted { usage: None });
    assert_eq!(acc, expected);
}

#[test]
fn exec_records_leave_error_result_gate_unset_without_diagnostic() {
    let mut acc = StreamAccumulator::default();
    for record in [
        StreamRecord::ProvisionalError {
            subtype: "error".into(),
        },
        StreamRecord::TurnCompleted { usage: None },
        StreamRecord::FinalMessage("answer".into()),
    ] {
        acc.apply(record);
        assert!(!acc.error_result_seen);
    }
}

#[test]
fn notices_keep_the_first_hundred() {
    let mut acc = seeded();
    let mut expected = acc.clone();
    expected.notices = (0..100).map(|i| i.to_string()).collect();
    for i in 0..102 {
        acc.apply(StreamRecord::Notice(i.to_string()));
    }
    assert_eq!(acc, expected);
}

#[test]
fn provisional_error_and_completed_turn_replace_each_others_terminal() {
    let mut acc = StreamAccumulator::default();
    let error = StreamRecord::ProvisionalError {
        subtype: "error".into(),
    };
    acc.apply(error.clone());
    assert_eq!(
        acc.terminal,
        Some(terminal("error", true, ResultClass::Error))
    );
    acc.apply(StreamRecord::TurnCompleted { usage: None });
    assert_eq!(
        acc.terminal,
        Some(terminal("turn.completed", false, ResultClass::Success))
    );
    acc.apply(error);
    assert_eq!(
        acc.terminal,
        Some(terminal("error", true, ResultClass::Error))
    );
    assert_eq!(acc.is_error, None);
}
