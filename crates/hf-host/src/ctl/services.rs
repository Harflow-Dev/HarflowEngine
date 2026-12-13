//! Composition of the ctl effects: environment, host identity, the state observer and, on
//! macOS arm64, the store-backed reads.
use hf_application::ctl::{
    state_inspect::{ProposalPorts, StorePolicy, inspect_state},
    task_reads::{ArtifactTargetPort, PendingLimits, Reads},
};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use hf_domain::ctl::caller::EnvMarkers;
use hf_domain::{
    ctl::{
        identity::HostIdentity,
        inspect::StateInspection,
        state_root::{InvalidStateRoot, StateRoot},
    },
    process::ProcessIdentity,
};
use hf_interfaces::ctl::{
    dispatch::CtlServices, recovery_codec::JsonRecoveryCodec, state_codec::JsonStateCodec,
};
use hf_platform::ctl::{
    inventory::FsInventory, operation_id::OsOperationIds, state_observer::FsStateObserver,
    state_root::resolve_state_root,
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use super::store_reads::{FsRoots, SnapshotStore};

/// The deadline of one read command.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const READ_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
static SYSTEM_PS: hf_platform::process::PsProcessView =
    hf_platform::process::PsProcessView::system();

/// The services of one command: what an artifact read keeps between its artifacts lives
/// here and goes with the command.
pub struct HostServices {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    artifact_targets: hf_platform::ctl::artifact_target::CommandArtifactTargets,
}

impl HostServices {
    pub fn new() -> Self {
        Self {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            artifact_targets: hf_platform::ctl::artifact_target::CommandArtifactTargets::new(),
        }
    }
}

impl CtlServices for HostServices {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn survivor_report(
        &self,
        binding: &hf_domain::survivor::ReportingBinding,
        terminal: bool,
        deadline: std::time::Instant,
    ) -> Option<hf_interfaces::survivor::Report> {
        let bound = deadline.min(std::time::Instant::now() + std::time::Duration::from_millis(60));
        let sample = |pid| hf_platform::process::sample_survivor(pid, bound);
        hf_interfaces::survivor::project_binding(binding, terminal, sample, || {
            self.now_micros().and_then(|at| u64::try_from(at).ok())
        })
    }

    fn cancel_task(
        &self,
        root: &StateRoot,
        raw: &str,
    ) -> Result<
        hf_application::ctl::task_control::CancelReply,
        hf_application::ctl::task_control::ControlFailure,
    > {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            hf_host::task_runtime::cancel_task_with(root, raw, &|| self.reads())
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = (root, raw);
            Err(
                hf_application::ctl::task_control::ControlFailure::InvalidParams(
                    "Cancellation is unavailable on this platform.".into(),
                ),
            )
        }
    }
    fn resume_task(
        &self,
        root: &StateRoot,
        raw: &str,
        text: Option<&str>,
    ) -> Result<(), hf_application::ctl::task_control::ControlFailure> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            hf_host::task_runtime::resume_task(root, raw, text)
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = (root, raw, text);
            Err(
                hf_application::ctl::task_control::ControlFailure::InvalidParams(
                    "Resume is unavailable on this platform.".into(),
                ),
            )
        }
    }
    fn run_task(
        &self,
        root: &StateRoot,
        request: &hf_application::ctl::task_run::RunRequest,
    ) -> Result<String, hf_application::ctl::task_run::RunFailure> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            hf_host::task_runtime::run_for_ctl_exit(root, request)
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = (root, request);
            Err(hf_application::ctl::task_run::RunFailure::Refused(
                "Execution is unavailable on this platform.".into(),
            ))
        }
    }

    fn register_artifact(
        &self,
        request: &hf_application::ctl::artifact_register::RegisterRequest,
    ) -> Result<
        hf_application::ctl::artifact_register::Registered,
        hf_application::ctl::artifact_register::RegisterFailure,
    > {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let root = self.resolve_state_root().map_err(|invalid| {
                hf_application::ctl::artifact_register::RegisterFailure::Artifact(
                    invalid.message.to_string(),
                )
            })?;
            hf_host::task_runtime::register_artifact(&root, request)
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = request;
            Err(
                hf_application::ctl::artifact_register::RegisterFailure::Artifact(
                    "Artifact registration is unavailable on this platform.".into(),
                ),
            )
        }
    }

    fn workflow_input(&self, source: &str) -> Result<String, String> {
        super::workflow_services::input(source)
    }
    fn workflow_validate(
        &self,
        root: &StateRoot,
        definition: &hf_domain::workflow::json::Json,
    ) -> Result<hf_application::workflow::ctl::Validation, hf_application::workflow::ctl::CtlFailure>
    {
        super::workflow_services::validate(self, root, definition)
    }
    fn workflow_list(
        &self,
        root: &StateRoot,
    ) -> Result<Vec<hf_domain::workflow::json::JsonObject>, hf_application::workflow::ctl::CtlFailure>
    {
        super::workflow_services::list(self, root)
    }
    fn workflow_get(
        &self,
        root: &StateRoot,
        name: &str,
    ) -> Result<hf_domain::workflow::json::JsonObject, hf_application::workflow::ctl::CtlFailure>
    {
        super::workflow_services::get(self, root, name)
    }
    fn workflow_save(
        &self,
        root: &StateRoot,
        name: &str,
        definition: &hf_domain::workflow::json::JsonObject,
        expected: &hf_application::workflow::save::SaveExpectations,
    ) -> Result<hf_domain::workflow::json::JsonObject, hf_application::workflow::ctl::CtlFailure>
    {
        super::workflow_services::save(self, root, name, definition, expected)
    }
    fn workflow_delete(
        &self,
        root: &StateRoot,
        name: &str,
    ) -> Result<
        hf_application::workflow::catalog::DeleteResult,
        hf_application::workflow::ctl::CtlFailure,
    > {
        super::workflow_services::delete(self, root, name)
    }

    #[cfg(unix)]
    fn allowlist_port(&self) -> Option<&dyn hf_application::mcp_allowlist::port::AllowlistPort> {
        Some(&super::allowlist_host::HostAllowlist)
    }

    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        resolve_state_root(std::env::var_os("HARFLOW_STATE_ROOT"))
    }
    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust(std::env::consts::OS, std::env::consts::ARCH)
    }
    fn inspect(&self, root: &StateRoot) -> StateInspection {
        let policy = StorePolicy {
            schema_version: hf_storage::SCHEMA_VERSION,
            application_id: hf_storage::APPLICATION_ID,
        };
        let ports = ProposalPorts {
            inventory: &FsInventory,
            codec: &JsonRecoveryCodec,
            digest: &hf_storage::Sha256Digest,
            ids: &OsOperationIds,
        };
        inspect_state(&FsStateObserver, &JsonStateCodec, policy, &ports, root)
    }
    fn recover(
        &self,
        root: &StateRoot,
        operation_id: &str,
        confirmation_token: &str,
    ) -> Result<
        hf_application::ctl::state_recover::journal::RecoveryResult,
        hf_application::ctl::state_recover::flow::RecoveryFailure,
    > {
        #[cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
        {
            super::state_recover::recover(root, operation_id, confirmation_token)
        }
        #[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
        {
            let _ = (root, operation_id, confirmation_token);
            Err(
                hf_application::ctl::state_recover::flow::RecoveryError::InfrastructureUnavailable
                    .into(),
            )
        }
    }
    fn recovery_supported(&self) -> bool {
        cfg!(any(
            all(target_os = "macos", target_arch = "aarch64"),
            target_os = "linux"
        ))
    }
    fn store_reads_supported(&self) -> bool {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
    }
    fn task_watch(
        &self,
        root: &StateRoot,
    ) -> Option<Box<dyn hf_application::ctl::task_reads::WatchOpenPort + '_>> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(Box::new(super::store_watch::StoreWatch::new(root)))
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = root;
            None
        }
    }
    fn reads(&self) -> Option<Reads<'_>> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(Reads {
                roots: &FsRoots,
                store: &SnapshotStore,
                process: &SYSTEM_PS,
                markers: EnvMarkers::observe(&|key| {
                    std::env::var_os(key).map(|value| !value.is_empty())
                }),
                deadline: std::time::Instant::now() + READ_BUDGET,
            })
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            None
        }
    }
    fn artifact_targets(&self) -> Option<&dyn ArtifactTargetPort> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(&self.artifact_targets)
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            None
        }
    }
    fn root_task_marker(&self) -> bool {
        std::env::var_os("HARFLOW_ROOT_TASK_ID").is_some_and(|value| !value.is_empty())
    }
    fn now_micros(&self) -> Option<i64> {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_micros()).ok())
    }
    /// A debug-only test seam: `HARFLOW_STATISTICS_BUDGET_MS` replaces the two-second budget so
    /// a test can exhaust it on a small store. A release build always uses the default.
    fn statistics_budget(&self) -> std::time::Duration {
        let default = hf_application::ctl::task_reads::STATISTICS_BUDGET;
        #[cfg(debug_assertions)]
        {
            std::env::var("HARFLOW_STATISTICS_BUDGET_MS")
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
                .map_or(default, std::time::Duration::from_millis)
        }
        #[cfg(not(debug_assertions))]
        {
            default
        }
    }
    /// A debug-only test seam: `HARFLOW_STATISTICS_EXPIRE_AFTER_ROWS=N` counts the statistics
    /// budget as spent once N rows are read. It can only shorten the budget, and a release
    /// build never reads it.
    fn statistics_expire_after_rows(&self) -> Option<usize> {
        #[cfg(debug_assertions)]
        {
            std::env::var("HARFLOW_STATISTICS_EXPIRE_AFTER_ROWS")
                .ok()
                .and_then(|text| text.parse::<usize>().ok())
        }
        #[cfg(not(debug_assertions))]
        {
            None
        }
    }
    /// A debug-only test seam: `HARFLOW_PENDING_ENTRIES`, `HARFLOW_PENDING_NAME_BYTES` and
    /// `HARFLOW_PENDING_READ_BYTES` lower the namespace and read bounds so a test can reach
    /// them on a small store; they can never raise one. A release build always uses the contract's bounds.
    fn pending_limits(&self) -> PendingLimits {
        #[allow(unused_mut)]
        let mut limits = PendingLimits::default();
        #[cfg(debug_assertions)]
        {
            let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
            if let Some(value) = number("HARFLOW_PENDING_ENTRIES") {
                limits.entries = limits
                    .entries
                    .min(usize::try_from(value).unwrap_or(usize::MAX));
            }
            if let Some(value) = number("HARFLOW_PENDING_NAME_BYTES") {
                limits.name_bytes = limits
                    .name_bytes
                    .min(usize::try_from(value).unwrap_or(usize::MAX));
            }
            if let Some(value) = number("HARFLOW_PENDING_READ_BYTES") {
                limits.read_bytes = limits.read_bytes.min(value);
            }
        }
        limits
    }
    fn retention_days(&self) -> Option<String> {
        std::env::var_os("HARFLOW_RETENTION_DAYS").map(|value| value.to_string_lossy().into_owned())
    }
    fn observer_parent(&self) -> Option<ProcessIdentity> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            hf_platform::process::current_parent_identity()
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            None
        }
    }
    fn backend_capabilities(
        &self,
        backend: &str,
    ) -> Option<&'static hf_domain::backend_capabilities::BackendCapabilities> {
        (backend == "claude").then_some(&hf_backends::claude::CLAUDE_CAPABILITIES)
    }
}
