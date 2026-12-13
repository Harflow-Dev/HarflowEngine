#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Device numbers wider than `i32` (a Linux `dev_t` is a `u64`) survive the confirmation
//! token and the recovery journal unchanged, so a token built by `state-inspect` binds the
//! same device when `state-recover` reads it back.
use hf_application::ctl::state_recover::{
    evidence::{Basis, OwnerEvidence},
    journal::{JournalPhase, RecoveryJournal},
};
use hf_domain::ctl::{
    identity::PRODUCT_VERSION,
    recovery_proposal::{
        EntryBody, EntryStat, FileIdentity, Inventory, InventoryEntry, RecoveryProposal,
    },
};
use hf_interfaces::ctl::{
    recovery_codec::{decode_token, encode_proposal, encode_token},
    recovery_journal::{decode_journal, encode_journal},
};
use std::collections::BTreeMap;

const OP: &str = "0123456789abcdef0123456789abcdef";
const ROOT: &str = "/tmp/wide-device-root";
/// Above `i32::MAX`, as `st_dev as i64` records a Linux device such as `0x8_0000_0007`.
const WIDE: i64 = 0x8_0000_0007;

fn proposal(dev: i64) -> RecoveryProposal {
    RecoveryProposal {
        state_root: ROOT.into(),
        engine_version: PRODUCT_VERSION.into(),
        root_identity: FileIdentity { dev, ino: 10 },
        lock_identity: Some(FileIdentity { dev, ino: 11 }),
        inventory_sha256: "a".repeat(64),
        operation_id: OP.into(),
        prior_journal_sha256: None,
    }
}

fn journal(dev: i64) -> RecoveryJournal {
    let proposal = proposal(dev);
    let root = proposal.root_identity;
    let lock = FileIdentity { dev, ino: 11 };
    let mut entries = BTreeMap::new();
    entries.insert(
        "store.identity".to_string(),
        InventoryEntry {
            stat: EntryStat {
                dev,
                ino: 30,
                mode: 0o100_644,
                size: 4,
                mtime_ns: 5,
            },
            body: EntryBody::File,
        },
    );
    RecoveryJournal {
        engine_version: PRODUCT_VERSION.into(),
        state_root: ROOT.into(),
        operation_id: OP.into(),
        backup_path: proposal.backup_path(),
        proposal,
        root_identity: root,
        lock_identity: lock,
        inventory: Inventory {
            root,
            lock: Some(lock),
            entries,
        },
        created_at: "2026-11-16T00:00:00Z".into(),
        phase: JournalPhase::Prepared,
        backup_identity: Some(FileIdentity { dev, ino: 12 }),
        data_identity: Some(FileIdentity { dev, ino: 13 }),
        staging: None,
        staged: None,
        result: None,
        previous_journal_bytes: None,
        owner_evidence: OwnerEvidence {
            basis: Basis::Clear,
            checked: Vec::new(),
        },
    }
}

#[test]
fn token_keeps_a_device_above_i32_max_and_a_wrapped_negative_one() {
    for dev in [WIDE, i64::from(u32::MAX) + 1, -1, i64::MIN] {
        let original = proposal(dev);
        assert!(
            encode_proposal(&original).contains(&format!("[{dev},10]")),
            "{dev}"
        );
        let decoded = decode_token(&encode_token(&original)).unwrap();
        assert_eq!(decoded, original, "{dev}");
        assert_eq!(decoded.root_identity.dev, dev);
    }
}

#[test]
fn journal_keeps_every_wide_device_identity() {
    for dev in [WIDE, -1, i64::MIN] {
        let original = journal(dev);
        let bytes = encode_journal(&original).unwrap();
        assert_eq!(decode_journal(&bytes).unwrap(), original, "{dev}");
    }
}
