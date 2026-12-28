#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Admission of a caller environment: ordering, the shared bounds, the typed refusal and
//! the generic refusal that non-UTF-8 text and key-shape failures keep.
use crate::task_runtime::{
    Error,
    dispatch_failure::{self, Stage, failure},
    dispatch_policy::environment_from,
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::environment::{
    MAX_ENVIRONMENT_BYTES, MAX_ENVIRONMENT_ENTRIES, MAX_ENVIRONMENT_KEY_BYTES,
    MAX_ENVIRONMENT_RECORD_BYTES,
};
use hf_interfaces::task_runtime::{decode_environment, encode_environment};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::Path};

type Input = Vec<(OsString, OsString)>;

fn os(text: &str) -> OsString {
    OsString::from(text)
}
fn entry(key: &str, value: usize) -> (OsString, OsString) {
    (os(key), os(&"v".repeat(value)))
}
fn numbered(count: usize) -> Input {
    (0..count)
        .map(|i| (os(&format!("K{i:05}")), os("x")))
        .collect()
}
fn admitted(values: Input) -> Result<(), Error> {
    environment_from(values).map(|_| ())
}
fn assert_bounds(values: Input) {
    let result = admitted(values);
    assert!(
        matches!(result, Err(Error::EnvironmentBounds)),
        "{result:?}"
    );
}
fn assert_generic(values: Input) {
    let result = admitted(values);
    assert!(matches!(result, Err(Error::Refused)), "{result:?}");
}
fn six(value: usize) -> Input {
    ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|k| entry(k, value))
        .collect()
}

#[test]
fn an_environment_is_sorted_and_encoded_canonically() {
    let (sorted, encoded) = environment_from(vec![
        (os("ZED"), os("1")),
        (os("ALPHA"), os("")),
        (os("MID"), os("a\nb")),
    ])
    .unwrap();
    let keys: Vec<_> = sorted.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["ALPHA", "MID", "ZED"]);
    assert_eq!(encoded, encode_environment(&sorted).unwrap());
    assert_eq!(decode_environment(&encoded).unwrap(), sorted);
    assert!(environment_from(Vec::new()).unwrap().0.is_empty());
}

#[test]
fn count_boundary() {
    assert!(admitted(numbered(MAX_ENVIRONMENT_ENTRIES)).is_ok());
    assert_bounds(numbered(MAX_ENVIRONMENT_ENTRIES + 1));
    assert!(admitted(numbered(300)).is_ok());
}

#[test]
fn record_and_key_boundaries() {
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 3;
    assert!(admitted(vec![entry("K", at)]).is_ok());
    assert_bounds(vec![entry("K", at + 1)]);
    let key = "K".repeat(MAX_ENVIRONMENT_KEY_BYTES);
    let at = MAX_ENVIRONMENT_RECORD_BYTES - 2 - MAX_ENVIRONMENT_KEY_BYTES;
    assert!(admitted(vec![entry(&key, at)]).is_ok());
    assert_bounds(vec![entry(&key, at + 1)]);
    assert_bounds(vec![entry(&format!("{key}K"), 0)]);
}

#[test]
fn total_boundary() {
    let value = MAX_ENVIRONMENT_BYTES / 6 - 11;
    assert!(admitted(six(value)).is_ok());
    assert_bounds(six(value + 1));
    let mut extra = six(value);
    extra.push(entry("G", 0));
    assert_bounds(extra);
}

#[test]
fn multibyte_text_is_measured_in_bytes() {
    let mut text = "\u{e9}".repeat(65_534);
    text.push('a');
    assert_eq!(text.len(), MAX_ENVIRONMENT_RECORD_BYTES - 3);
    assert!(admitted(vec![(os("K"), os(&text))]).is_ok());
    text.push('a');
    assert_bounds(vec![(os("K"), os(&text))]);
    let key = "\u{1F980}".repeat(MAX_ENVIRONMENT_KEY_BYTES / 4);
    assert!(admitted(vec![(os(&key), os("x"))]).is_ok());
    assert_bounds(vec![(os(&format!("{key}\u{e9}")), os("x"))]);
}

#[test]
fn non_utf8_and_key_shape_failures_are_the_generic_refusal() {
    assert_generic(vec![(os("K"), OsString::from_vec(vec![0xff, 0xfe]))]);
    assert_generic(vec![(OsString::from_vec(vec![b'K', 0xc3]), os("v"))]);
    assert_generic(vec![(os(""), os("v"))]);
    assert_generic(vec![(os("A=B"), os("v"))]);
    assert_generic(vec![(os("DUP"), os("1")), (os("DUP"), os("2"))]);
    assert_generic(vec![(os("K"), os("a\0b"))]);
}

#[test]
fn generic_causes_win_over_an_oversize_environment() {
    let mut values = numbered(MAX_ENVIRONMENT_ENTRIES + 1);
    values.push((os("K"), OsString::from_vec(vec![0xff])));
    assert_generic(values);
    let mut values = numbered(MAX_ENVIRONMENT_ENTRIES + 1);
    values.push((os("A=B"), os("v")));
    assert_generic(values);
    let mut values = six(MAX_ENVIRONMENT_BYTES / 6);
    values.push((os(""), os("v")));
    assert_generic(values);
}

#[test]
fn the_bound_refusal_is_typed_clear_and_state_free() {
    for mapped in [
        dispatch_failure::admission(&Error::EnvironmentBounds),
        failure(
            Path::new("/state/root"),
            &Error::EnvironmentBounds,
            Stage::Open,
        ),
    ] {
        let RunFailure::Refused(text) = mapped else {
            panic!("expected a refusal: {mapped:?}");
        };
        assert!(text.contains("4096 variables"), "{text}");
        assert!(text.contains("128 KiB per variable"), "{text}");
        assert!(text.contains("768 KiB in total"), "{text}");
        assert!(text.ends_with("No state was changed."), "{text}");
        assert!(!text.contains("/state/root"), "{text}");
    }
}

#[test]
fn other_admission_errors_keep_the_generic_refusal() {
    for error in [
        Error::Refused,
        Error::Poisoned,
        Error::NotStarted("x".into()),
    ] {
        let RunFailure::Refused(text) = dispatch_failure::admission(&error) else {
            panic!("expected a refusal");
        };
        assert_eq!(text, "Standalone launch admission refused or incomplete.");
    }
}

#[test]
fn codex_filters_before_utf8_validation_and_encoding() {
    use crate::task_runtime::dispatch_policy::environment_for;
    use hf_domain::launch_options::LaunchBackend::Codex;

    let mut names = [
        "HOME",
        "PATH",
        "CODEX_HOME",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "CODEX_CA_CERTIFICATE",
    ];
    names.sort_unstable();
    let mut input: Input = names.iter().map(|name| (os(name), os("v"))).collect();
    input.extend([
        (os("OPENAI_API_KEY"), os("secret")),
        (os("HARFLOW_TASK_ID"), os("task")),
        (os("UNLISTED"), OsString::from_vec(vec![0xff])),
    ]);
    let (filtered, encoded) = environment_for(Codex, input.clone()).unwrap();
    assert_eq!(
        filtered
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        names
    );
    assert_eq!(decode_environment(&encoded).unwrap(), filtered);
    input.push((os("PATH"), os("duplicate")));
    assert!(matches!(environment_for(Codex, input), Err(Error::Refused)));
    assert!(matches!(
        environment_for(Codex, [(os("HOME"), OsString::from_vec(vec![0xff]))]),
        Err(Error::Refused)
    ));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn codex_probe_and_child_receive_only_the_reduced_environment() {
    use crate::task_runtime::{dispatch_policy::environment_for, launch_backend};
    use hf_application::task_launch::BackendDiscoveryPort;
    use hf_domain::{launch_options::LaunchBackend::Codex, process::ProcessExit};
    use hf_platform::{
        backend_launch::{PathBackendDiscovery, observe_selection},
        process::{MacIdentity, RetainedOwnedChild, SpawnSpec},
    };
    use std::{fs, os::unix::fs::PermissionsExt, time::Instant};

    super::cancel_subprocess::require_case(
        "task_runtime::tests::dispatch_environment::codex_probe_and_child_receive_only_the_reduced_environment",
    );
    let ctx = super::harness::Ctx::new("codex-environment");
    let program = ctx.dir.join("codex");
    fs::write(&program, concat!(
        "#!/bin/sh\n",
        "test \"$HOME\" = /selected && test -z \"$OPENAI_API_KEY$HARFLOW_TASK_ID$UNLISTED\" || exit 3\n",
        "if test \"$1\" = --version; then printf 'codex-cli 0.179.0\\n'; ",
        "printf 'warning\\n' >&2; fi\n",
    )).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let (_, encoded) = environment_for(
        Codex,
        [
            (os("PATH"), ctx.dir.as_os_str().to_owned()),
            (os("HOME"), os("/selected")),
            (os("OPENAI_API_KEY"), os("secret")),
            (os("HARFLOW_TASK_ID"), os("task")),
            (os("UNLISTED"), OsString::from_vec(vec![0xff])),
        ],
    )
    .unwrap();
    let environment: Vec<_> = decode_environment(&encoded)
        .unwrap()
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect();
    let deadline = super::harness::deadline();
    let backend = launch_backend::program(Codex);
    let pin =
        observe_selection(backend, &environment, &hf_storage::Sha256Digest, deadline).unwrap();
    let mut discovery = PathBackendDiscovery::new_pinned(
        backend,
        hf_storage::Sha256Digest,
        environment.clone(),
        pin,
    );
    let discovered = discovery.discover(deadline).unwrap();
    assert_eq!(discovered.version, "0.179.0");
    let mut child = RetainedOwnedChild::spawn(
        SpawnSpec {
            executable: discovered.binary.physical_path.into(),
            cwd: std::env::current_dir().unwrap(),
            args: vec![os("exec")],
            environment,
            capture_limit: 4096,
        },
        &MacIdentity,
        deadline,
    )
    .unwrap();
    while child.try_wait().unwrap() == ProcessExit::Unobserved {
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(child.exit(), ProcessExit::Code(0));
}
