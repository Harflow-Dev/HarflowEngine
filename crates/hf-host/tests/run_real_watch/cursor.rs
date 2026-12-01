use super::{
    Budget,
    command::{Capture, Reply},
};
use crate::support::Scratch;
use hf_application::{digest::DigestPort, task_watch::WatchCodecPort};
use hf_domain::{task_watch::WatchCursor, workflow::json::Json};
use hf_interfaces::watch_codec::WatchJsonCodec;
use hf_storage::Sha256Digest;
use std::{fs, time::Duration};

pub fn field<'a>(document: &'a Json, key: &str) -> &'a Json {
    document
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key}: {document:?}"))
}
pub fn root(scratch: &Scratch) -> String {
    let path = fs::canonicalize(&scratch.root).unwrap();
    Sha256Digest
        .digest_parts(&[path.as_os_str().as_encoded_bytes()])
        .as_str()[..32]
        .to_owned()
}
pub fn decode(reply: &Reply, scratch: &Scratch) -> WatchCursor {
    assert_eq!(reply.code, Some(0), "{reply:?}");
    let document = reply.json();
    WatchJsonCodec
        .decode(
            field(field(&document, "result"), "cursor")
                .as_str()
                .unwrap(),
            &root(scratch),
        )
        .unwrap()
}
pub fn state(reply: &Reply) -> String {
    field(field(&reply.json(), "result"), "state")
        .as_str()
        .unwrap()
        .to_owned()
}
pub fn watch(scratch: &Scratch, cursor: Option<&WatchCursor>, wait: u32) -> Capture {
    let mut args = vec![
        "task-list-watch".to_owned(),
        "--wait-seconds".into(),
        wait.to_string(),
        "--json".into(),
    ];
    if let Some(cursor) = cursor {
        args.extend(["--cursor".into(), WatchJsonCodec.encode(cursor).unwrap()]);
    }
    Capture::spawn(scratch, "", &args, &[])
}
pub fn baseline(scratch: &Scratch, budget: &Budget) -> WatchCursor {
    let reply = watch(scratch, None, 30).within(budget, Duration::from_secs(5));
    assert_eq!(state(&reply), "baseline", "{reply:?}");
    decode(&reply, scratch)
}
pub fn healthy(reply: &Reply, scratch: &Scratch, supplied: &WatchCursor, wait: u32) -> WatchCursor {
    let next = decode(reply, scratch);
    assert_eq!(next.root, supplied.root);
    assert_eq!(next.epoch, supplied.epoch);
    match state(reply).as_str() {
        "changed" => assert!(next.revision > supplied.revision, "{reply:?}"),
        "timeout" => {
            assert_eq!(&next, supplied);
            assert!(
                reply.elapsed() >= Duration::from_secs(u64::from(wait)),
                "early timeout: {reply:?}"
            );
            assert!(
                reply.elapsed() <= Duration::from_millis(u64::from(wait) * 1000 + 2500),
                "late timeout: {reply:?}"
            );
        }
        _ => panic!("unhealthy watch reply: {reply:?}"),
    }
    next
}
pub fn quiet(scratch: &Scratch, mut cursor: WatchCursor, budget: &Budget) -> WatchCursor {
    for _ in 0..5 {
        let reply = watch(scratch, Some(&cursor), 1).within(budget, Duration::from_millis(3500));
        cursor = healthy(&reply, scratch, &cursor, 1);
        if state(&reply) == "timeout" {
            return cursor;
        }
    }
    panic!("could not establish a quiet held cursor");
}
pub fn invalids(scratch: &Scratch, cursor: &WatchCursor, budget: &Budget) {
    let mut wrong_root = cursor.clone();
    wrong_root.root = alternate(&cursor.root);
    // A fresh real cursor's fields, with only its scope changed.
    let wrong_scope = scope_specimen(cursor);
    for value in [
        "%%%".to_owned(),
        "eA==".into(),
        wrong_scope,
        WatchJsonCodec.encode(&wrong_root).unwrap(),
    ] {
        let reply = Capture::spawn(
            scratch,
            "",
            &[
                "task-list-watch",
                "--cursor",
                &value,
                "--wait-seconds",
                "0",
                "--json",
            ],
            &[],
        )
        .within(budget, Duration::from_secs(3));
        assert_eq!(reply.code, Some(1), "{reply:?}");
        assert_eq!(
            field(field(&reply.json(), "error"), "code").as_str(),
            Some("task_list_watch_cursor_invalid"),
            "{reply:?}"
        );
    }
    for (reason, variant) in [
        (
            "epoch_changed",
            WatchCursor {
                epoch: alternate(&cursor.epoch),
                ..cursor.clone()
            },
        ),
        (
            "discontinuity",
            WatchCursor {
                revision: cursor.revision + 1000,
                ..cursor.clone()
            },
        ),
    ] {
        let reply = watch(scratch, Some(&variant), 0).within(budget, Duration::from_secs(3));
        assert_eq!(state(&reply), "reset", "{reply:?}");
        assert_eq!(
            field(field(&reply.json(), "result"), "reason").as_str(),
            Some(reason)
        );
        assert_eq!(decode(&reply, scratch), *cursor);
    }
    for (value, diagnostic) in [
        ("-1", "--wait-seconds must be 0..30"),
        ("x", "invalid int value"),
    ] {
        let reply = Capture::spawn(
            scratch,
            "",
            &["task-list-watch", "--wait-seconds", value, "--json"],
            &[],
        )
        .within(budget, Duration::from_secs(3));
        assert_eq!(reply.code, Some(2), "{reply:?}");
        assert!(reply.err.contains(diagnostic), "{reply:?}");
    }
}
fn alternate(value: &str) -> String {
    if value == "0".repeat(32) {
        "1".repeat(32)
    } else {
        "0".repeat(32)
    }
}

/// Base64 specimen encoding avoids a new test-only package edge.
fn scope_specimen(cursor: &WatchCursor) -> String {
    let json = format!(
        r#"{{"v":1,"scope":"other","root":"{}","epoch":"{}","revision":{}}}"#,
        cursor.root, cursor.epoch, cursor.revision
    );
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut encoded = String::new();
    for bytes in json.as_bytes().chunks(3) {
        let a = bytes[0];
        let b = bytes.get(1).copied().unwrap_or(0);
        let c = bytes.get(2).copied().unwrap_or(0);
        encoded.push(char::from(ALPHABET[usize::from(a >> 2)]));
        encoded.push(char::from(ALPHABET[usize::from(((a & 3) << 4) | (b >> 4))]));
        encoded.push(if bytes.len() > 1 {
            char::from(ALPHABET[usize::from(((b & 15) << 2) | (c >> 6))])
        } else {
            '='
        });
        encoded.push(if bytes.len() > 2 {
            char::from(ALPHABET[usize::from(c & 63)])
        } else {
            '='
        });
    }
    encoded
}
