//! Shared builders for the P05a launch contract tests: a valid invitation, a stand-in digest
//! port, and enforcement records taken from the vendored Python reference fixture.
#![allow(dead_code)]
use hf_application::{owner_runtime::DigestPort, task_lifecycle::InitialProjectionFacts};
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    capture::FileIdentity,
    launch_options::{
        ClaudePromptPolicy, Freedom, LaunchOptions, ReasoningEffort, StdinShape, TurnCap,
    },
    ownership::{Digest, Id},
    prepared_launch::{BinaryMetadata, BinaryPin},
    process::ProcessIdentity,
    recovery::SourceStamp,
    task_launch::CliSessionId,
    task_lifecycle::LifecycleBinding,
    task_read::TaskId,
    task_runtime::ProductionInvitation,
};
use hf_interfaces::task_runtime::{InitialLaunchMetadata, LaunchMetadata};
use serde_json::Value;

/// Python reference enforcement documents (HarflowMCP 3ce4b9d), vendored for the host tests.
const ENFORCEMENT: &str =
    include_str!("../../../hf-host/tests/fixtures/claude_launch_p05a/enforcement.txt");
pub const READ_ONLY_NOTE: &str = "Read-only describes agent tool permissions; the harness may still persist session history, logs and configuration in its own user state directory.";

pub fn task_id() -> TaskId {
    TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap()
}
pub fn cli_session() -> CliSessionId {
    CliSessionId::new("123e4567-e89b-12d3-a456-426614174000".into()).unwrap()
}
pub fn digest() -> Digest {
    Digest::new("a".repeat(64)).unwrap()
}
pub fn id(byte: u8) -> Id {
    Id::new(format!("{byte:032x}")).unwrap()
}

/// The production digest port: SHA-256 of the concatenated parts.
pub struct FakeDigest;
impl DigestPort for FakeDigest {
    fn digest_parts(&self, parts: &[&[u8]]) -> Digest {
        Digest::new(sha256_hex(&parts.concat())).unwrap()
    }
}

pub fn invitation() -> ProductionInvitation {
    let binding = LifecycleBinding {
        task: task_id(),
        operation: id(1),
        attempt: id(2),
        generation: id(3),
    };
    let stamp = |inode| FileIdentity { device: 1, inode };
    let binary = |name: &str, inode| BinaryPin {
        logical_path: format!("/usr/local/bin/{name}"),
        physical_path: format!("/opt/harflow/{name}"),
        metadata: BinaryMetadata {
            identity: stamp(inode),
            length: 4096,
            modified_seconds: 1_700_000_000,
            modified_nanoseconds: 0,
            changed_seconds: 1_700_000_000,
            changed_nanoseconds: 0,
        },
        digest: digest(),
    };
    let boot = "01234567-89ab-cdef-0123-456789abcdef";
    ProductionInvitation {
        source: SourceStamp {
            generation: binding.generation.clone(),
            root: stamp(2),
            database: stamp(3),
            marker: stamp(4),
            store_lock: stamp(5),
            io_lock: stamp(6),
        },
        binding,
        reservation: id(4),
        ownership_session: id(5),
        session: Some(cli_session()),
        caller: ProcessIdentity::new(4500, 1_768_000_000, 1, boot.into()).unwrap(),
        dispatcher: ProcessIdentity::new(4501, 1_768_000_001, 2, boot.into()).unwrap(),
        ctl: binary("harflow-ctl", 7),
        backend: binary("claude", 8),
        cwd: "/workspace/repo".into(),
        environment_digest: digest(),
        prompt_digest: digest(),
        metadata_digest: digest(),
        configuration_digest: digest(),
        invocation_digest: digest(),
        expected_version: "2.1.322".into(),
    }
}

pub fn facts<'a>(task: &'a TaskId, status: &'a str) -> InitialProjectionFacts<'a> {
    InitialProjectionFacts {
        task,
        backend: "claude",
        repo_path: "/workspace/repo",
        session_id: Some("123e4567-e89b-12d3-a456-426614174000"),
        status,
        started_at: "2026-01-10T10:00:00+00:00",
        title: Some("Initial task"),
        model: None,
        continuation_of: None,
        chain_root: None,
    }
}

fn hex_decode(text: &str) -> String {
    let bytes: Vec<u8> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}
/// The Python uncontrolled-network notice, hex decoded from the fixture.
pub fn reference_notice() -> String {
    let line = ENFORCEMENT
        .lines()
        .find(|l| l.starts_with("notice\t"))
        .unwrap();
    hex_decode(line.split('\t').nth(1).unwrap())
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}
/// The reference enforcement of a freedom (no network request), as the engine's record. The
/// record excludes the read-only note, which the projection adds.
pub fn enforcement(freedom: Freedom) -> Enforcement {
    let line = ENFORCEMENT
        .lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|f| f[0] == "enforcement" && f[1] == freedom.as_str() && f[2] == "-")
        .unwrap();
    let doc: Value = serde_json::from_str(line[3]).unwrap();
    let mut caveats = strings(&doc["caveats"]);
    if freedom == Freedom::ReadOnly {
        assert_eq!(caveats.pop().as_deref(), Some(READ_ONLY_NOTE));
    }
    let flag = |key: &str| doc[key].as_bool().unwrap();
    Enforcement {
        freedom,
        mechanism: doc["mechanism"].as_str().unwrap().to_owned(),
        os_enforced: flag("os_enforced"),
        writes_confined: flag("writes_confined"),
        writable_roots: strings(&doc["writable_roots"]),
        commit_push_blocked: flag("commit_push_blocked"),
        direct_commit_commands_denied: flag("direct_commit_commands_denied"),
        local_commit: LocalCommit::parse(doc["local_commit"].as_str().unwrap()).unwrap(),
        publish_attempts_allowed: flag("publish_attempts_allowed"),
        network_access: NetworkAccess::parse(doc["network_access"].as_str().unwrap()).unwrap(),
        caveats,
    }
}

pub struct Shape {
    pub freedom: Freedom,
    pub cap: Option<i128>,
    pub model: Option<&'static str>,
    pub effort: Option<ReasoningEffort>,
    pub network: Option<bool>,
    pub shape: StdinShape,
}
impl Shape {
    pub fn live(freedom: Freedom) -> Self {
        Self {
            freedom,
            cap: None,
            model: None,
            effort: None,
            network: None,
            shape: StdinShape::Live,
        }
    }
    pub fn capped(freedom: Freedom, shape: StdinShape) -> Self {
        Self {
            cap: Some(3),
            shape,
            ..Self::live(freedom)
        }
    }
    pub fn options(&self) -> LaunchOptions {
        LaunchOptions {
            freedom: self.freedom,
            max_turns: self.cap.and_then(TurnCap::new),
            model: self.model.map(str::to_owned),
            reasoning_effort: self.effort,
            network: self.network,
        }
    }
    pub fn launch(&self) -> LaunchMetadata {
        LaunchMetadata {
            options: self.options(),
            shape: self.shape,
            backend: hf_domain::launch_options::LaunchBackend::Claude(
                ClaudePromptPolicy::RecordedMac,
            ),
            enforcement: enforcement(self.freedom),
        }
    }
}

pub fn metadata(launch: Option<LaunchMetadata>) -> InitialLaunchMetadata {
    metadata_for(&invitation(), launch)
}
/// Metadata that states the same caller and configuration as `invitation`.
pub fn metadata_for(
    invitation: &ProductionInvitation,
    launch: Option<LaunchMetadata>,
) -> InitialLaunchMetadata {
    InitialLaunchMetadata {
        task: task_id(),
        session: invitation.session.clone(),
        repo: "/workspace/repo".into(),
        title: Some("Initial task".into()),
        model: launch.as_ref().and_then(|l| l.options.model.clone()),
        created_at: "2026-01-10T10:00:00+00:00".into(),
        caller_reference: format!(
            "{}:{}:{}:{}",
            invitation.caller.pid(),
            invitation.caller.start_seconds(),
            invitation.caller.start_microseconds(),
            invitation.caller.boot_uuid()
        ),
        configuration_reference: invitation.configuration_digest.as_str().into(),
        launch,
    }
}

pub const LEGACY_CONFIGURATION_DIGEST: &str =
    "6e02a7850e357be797b783eaadf7344fd5bb97ddcba2891452a58aa23d688e11";
/// The first checkpoint's invitation shape: the historical configuration digest.
pub fn legacy_invitation() -> ProductionInvitation {
    ProductionInvitation {
        configuration_digest: Digest::new(LEGACY_CONFIGURATION_DIGEST.into()).unwrap(),
        ..invitation()
    }
}

/// SHA-256 (FIPS 180-4), to pin byte-exact legacy documents measured on the base commit.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes(word.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (slot, add) in h.iter_mut().zip(v) {
            *slot = slot.wrapping_add(add);
        }
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

/// A declared v2 invitation for `launch`, with its prepared request. The digest port is the
/// production SHA-256 one, so the legacy shape also verifies.
pub fn declared_request(
    launch: &LaunchOptions,
    shape: StdinShape,
) -> (hf_domain::ownership::PreparedRequest, ProductionInvitation) {
    declared_request_with_policy(launch, shape, ClaudePromptPolicy::RecordedMac)
}
pub fn declared_request_with_policy(
    launch: &LaunchOptions,
    shape: StdinShape,
    prompt_policy: ClaudePromptPolicy,
) -> (hf_domain::ownership::PreparedRequest, ProductionInvitation) {
    declared_request_at_with_policy(launch, shape, "/workspace/repo", prompt_policy)
}
pub fn declared_request_at(
    launch: &LaunchOptions,
    shape: StdinShape,
    cwd: &str,
) -> (hf_domain::ownership::PreparedRequest, ProductionInvitation) {
    declared_request_at_with_policy(launch, shape, cwd, ClaudePromptPolicy::RecordedMac)
}
pub fn declared_request_at_with_policy(
    launch: &LaunchOptions,
    shape: StdinShape,
    cwd: &str,
    prompt_policy: ClaudePromptPolicy,
) -> (hf_domain::ownership::PreparedRequest, ProductionInvitation) {
    use hf_domain::task_runtime::BackgroundRequirement::Required;
    use hf_interfaces::task_runtime::{
        DeclaredLaunch, configuration_digest, encode_declared_launch,
    };
    let declared = DeclaredLaunch {
        requirement: Required,
        launch: launch.clone(),
        shape,
        backend: hf_domain::launch_options::LaunchBackend::Claude(prompt_policy),
    };
    let mut v = invitation();
    v.cwd = cwd.into();
    v.configuration_digest = configuration_digest(&FakeDigest, &declared).unwrap();
    let bytes = encode_declared_launch(&FakeDigest, &v, &declared).unwrap();
    let request = hf_domain::ownership::PreparedRequest {
        operation: v.binding.operation.clone(),
        session: v.ownership_session.clone(),
        reservation: v.reservation.clone(),
        attempt: v.binding.attempt.clone(),
        generation: v.binding.generation.clone(),
        digest: digest(),
        payload: bytes,
    };
    (request, v)
}
/// The launch intent a dispatcher would write for `metadata` against `invitation`.
pub fn intent_for(
    invitation: &ProductionInvitation,
    metadata: &InitialLaunchMetadata,
) -> hf_domain::task_runtime::LaunchIntentCreate {
    hf_domain::task_runtime::LaunchIntentCreate {
        task: task_id(),
        metadata: hf_interfaces::task_runtime::encode_metadata(metadata).unwrap(),
        metadata_digest: invitation.metadata_digest.clone(),
        prompt: "Summarize the repo".into(),
        prompt_digest: invitation.prompt_digest.clone(),
    }
}

/// The Python `Enforcement.as_dict()` document of a freedom, from the reference fixture.
pub fn reference_enforcement(freedom: Freedom) -> Value {
    let line = ENFORCEMENT
        .lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|f| f[0] == "enforcement" && f[1] == freedom.as_str() && f[2] == "-")
        .unwrap();
    serde_json::from_str(line[3]).unwrap()
}

pub fn evidence(
    cancel: Option<hf_domain::task_lifecycle::CancelIntent>,
) -> hf_domain::task_lifecycle::LifecycleEvidence {
    use hf_domain::{
        ownership::{Phase, PreparedRequest, Snapshot},
        task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    };
    let v = invitation();
    LifecycleEvidence {
        binding: v.binding.clone(),
        revision: 2,
        ownership: Snapshot {
            request: PreparedRequest {
                operation: v.binding.operation.clone(),
                session: v.ownership_session.clone(),
                reservation: v.reservation.clone(),
                attempt: v.binding.attempt.clone(),
                generation: v.binding.generation.clone(),
                digest: digest(),
                payload: Vec::new(),
            },
            phase: Phase::SpawnObserved,
            revision: 2,
            cancelled: cancel.is_some(),
            owner: None,
            child: None,
        },
        cancel,
        observation: ExecutionObservation::default(),
    }
}
