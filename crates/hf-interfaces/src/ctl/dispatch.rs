//! Maps one parsed invocation to stdout, stderr and an exit code.
pub use super::cli_backends::BackendPresence;
use super::{
    cli::{self, Parsed, UsageError},
    read_dispatch, render,
};
use hf_application::ctl::task_reads::{ArtifactTargetPort, PendingLimits, Reads};
use hf_application::workflow::{
    catalog::DeleteResult,
    ctl::{CtlFailure, Validation},
    save::SaveExpectations,
};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_domain::{
    ctl::{
        identity::{CTL_FORMAT, HostIdentity, PRODUCT_VERSION, PROGRAM, VERSION_INFO_FORMAT},
        inspect::StateInspection,
        state_root::{InvalidStateRoot, StateRoot},
    },
    process::ProcessIdentity,
};
use serde_json::json;
fn unavailable(what: &str) -> CtlFailure {
    CtlFailure::Refused(format!("{what} is unavailable on this platform."))
}

/// Everything with an effect, supplied by the composition root.
pub trait CtlServices {
    /// Whether advisory backend inventory is served, independent of state services.
    fn backend_inventory_supported(&self) -> bool {
        false
    }
    /// PATH presence only; no runtime capability or permission evidence.
    fn backend_inventory(&self) -> Option<BackendPresence> {
        None
    }
    fn survivor_report(
        &self,
        _binding: &hf_domain::survivor::ReportingBinding,
        _terminal: bool,
        _deadline: std::time::Instant,
    ) -> Option<serde_json::Value> {
        None
    }

    fn cancel_task(
        &self,
        _root: &StateRoot,
        _raw: &str,
    ) -> Result<
        hf_application::ctl::task_control::CancelReply,
        hf_application::ctl::task_control::ControlFailure,
    > {
        Err(
            hf_application::ctl::task_control::ControlFailure::InvalidParams(
                "Cancellation is unavailable on this platform.".into(),
            ),
        )
    }
    fn resume_task(
        &self,
        _root: &StateRoot,
        _raw: &str,
        _text: Option<&str>,
    ) -> Result<(), hf_application::ctl::task_control::ControlFailure> {
        Err(
            hf_application::ctl::task_control::ControlFailure::InvalidParams(
                "Resume is unavailable on this platform.".into(),
            ),
        )
    }
    fn run_task(
        &self,
        _root: &StateRoot,
        _request: &hf_application::ctl::task_run::RunRequest,
    ) -> Result<String, hf_application::ctl::task_run::RunFailure> {
        Err(hf_application::ctl::task_run::RunFailure::Refused(
            "Execution is unavailable on this platform.".into(),
        ))
    }
    /// The text of a workflow definition input: a file path, or `-` for standard input. At
    /// most 1 MiB; the refusal is the text to report.
    fn workflow_input(&self, _source: &str) -> Result<String, String> {
        Err("Workflow definitions cannot be read on this platform.".into())
    }
    fn workflow_validate(
        &self,
        _root: &StateRoot,
        _definition: &Json,
    ) -> Result<Validation, CtlFailure> {
        Err(unavailable("Workflow validation"))
    }
    fn workflow_list(&self, _root: &StateRoot) -> Result<Vec<JsonObject>, CtlFailure> {
        Err(unavailable("Workflow listing"))
    }
    fn workflow_get(&self, _root: &StateRoot, _name: &str) -> Result<JsonObject, CtlFailure> {
        Err(unavailable("Workflow reading"))
    }
    fn workflow_save(
        &self,
        _root: &StateRoot,
        _name: &str,
        _definition: &JsonObject,
        _expected: &SaveExpectations,
    ) -> Result<JsonObject, CtlFailure> {
        Err(unavailable("Workflow saving"))
    }
    fn workflow_delete(&self, _root: &StateRoot, _name: &str) -> Result<DeleteResult, CtlFailure> {
        Err(unavailable("Workflow deletion"))
    }
    /// The effects of `mcp-allowlist`; without them the command reports itself unavailable.
    fn allowlist_port(&self) -> Option<&dyn hf_application::mcp_allowlist::port::AllowlistPort> {
        None
    }
    fn caller_markers(&self) -> hf_domain::ctl::caller::EnvMarkers {
        self.reads().map(|reads| reads.markers).unwrap_or_default()
    }
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot>;
    fn host_identity(&self) -> HostIdentity;
    fn recover(
        &self,
        _root: &StateRoot,
        _operation_id: &str,
        _confirmation_token: &str,
    ) -> Result<
        hf_application::ctl::state_recover::journal::RecoveryResult,
        hf_application::ctl::state_recover::flow::RecoveryFailure,
    > {
        Err(
            hf_application::ctl::state_recover::flow::RecoveryError::InfrastructureUnavailable
                .into(),
        )
    }
    fn inspect(&self, root: &StateRoot) -> StateInspection;
    /// Whether the store-backed reads exist on this platform. Without them those commands
    /// are an invalid choice.
    fn store_reads_supported(&self) -> bool {
        false
    }
    /// Whether `state-recover` is served on this platform, independent of the store-backed
    /// reads. Without an override it follows them.
    fn recovery_supported(&self) -> bool {
        self.store_reads_supported()
    }
    /// Whether the task-control paths (`run`, `resume`, `register-artifact`, `task-artifacts`)
    /// exist on this platform. Without an override it follows the store-backed reads.
    fn control_supported(&self) -> bool {
        self.store_reads_supported()
    }
    /// Whether the setup host is compiled, independent of store, recovery and control.
    fn setup_supported(&self) -> bool {
        false
    }
    /// The root-bound session opener for the task-list wait.
    fn task_watch(
        &self,
        _root: &StateRoot,
    ) -> Option<Box<dyn hf_application::ctl::task_reads::WatchOpenPort + '_>> {
        None
    }
    /// The ports of the store-backed reads, with the deadline and markers of this invocation.
    fn reads(&self) -> Option<Reads<'_>> {
        None
    }
    /// Registers one artifact reference for the verified calling task.
    fn register_artifact(
        &self,
        _request: &hf_application::ctl::artifact_register::RegisterRequest,
    ) -> Result<
        hf_application::ctl::artifact_register::Registered,
        hf_application::ctl::artifact_register::RegisterFailure,
    > {
        Err(
            hf_application::ctl::artifact_register::RegisterFailure::Artifact(
                "Artifact registration is unavailable on this platform.".into(),
            ),
        )
    }
    /// The observer of artifact target files; without it `task-artifacts` is an invalid choice.
    fn artifact_targets(&self) -> Option<&dyn ArtifactTargetPort> {
        None
    }
    /// Whether the root task marker (`HARFLOW_ROOT_TASK_ID`) is set to a non-empty value.
    fn root_task_marker(&self) -> bool {
        false
    }
    /// The current instant, as microseconds since the Unix epoch; `None` when the clock is
    /// unavailable.
    fn now_micros(&self) -> Option<i64> {
        None
    }
    /// How long a statistics read may run before it gives up its page.
    fn statistics_budget(&self) -> std::time::Duration {
        hf_application::ctl::task_reads::STATISTICS_BUDGET
    }
    /// A count of rows after which a statistics read counts its budget as spent.
    fn statistics_expire_after_rows(&self) -> Option<usize> {
        None
    }
    /// The bounds of a pending launch read; only a test seam moves them.
    fn pending_limits(&self) -> PendingLimits {
        PendingLimits::default()
    }
    /// The value of `HARFLOW_RETENTION_DAYS`, when set.
    fn retention_days(&self) -> Option<String> {
        None
    }
    /// The qualified immediate parent, or `None` when it cannot be qualified alive.
    fn observer_parent(&self) -> Option<ProcessIdentity> {
        None
    }
    /// The capability record of a backend this engine build can start; `None` when it cannot.
    fn backend_capabilities(
        &self,
        _backend: &str,
    ) -> Option<&'static hf_domain::backend_capabilities::BackendCapabilities> {
        None
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}
impl Outcome {
    fn ok(stdout: String) -> Self {
        Self {
            stdout,
            ..Self::default()
        }
    }
}
fn usage(format: &str, json_requested: bool, error: &UsageError) -> Outcome {
    let stdout = if json_requested {
        render::line(&render::usage_error(format, &error.message))
    } else {
        String::new()
    };
    Outcome {
        stdout,
        stderr: format!("{}: error: {}\n", error.program, error.message),
        code: 2,
    }
}
fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|arg| names.contains(&arg.as_str()))
}
/// `--json` or a unique prefix of it, before any `--` terminator: the one decision every
/// error document of the invocation follows.
fn json_flagged(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| arg.len() > 2 && arg.starts_with("--") && "--json".starts_with(arg.as_str()))
}
pub(super) fn invalid_choice(command: &str, json_requested: bool) -> Outcome {
    let message = format!("argument command: invalid choice: '{command}'");
    let error = UsageError {
        program: cli::PROGRAM.to_string(),
        message,
    };
    usage(CTL_FORMAT, json_requested, &error)
}
pub fn dispatch(argv: &[String], services: &dyn CtlServices) -> Outcome {
    if argv.first().map(String::as_str) == Some("version-info") {
        let rest = argv.get(1..).unwrap_or_default();
        let json_requested = json_flagged(rest);
        return match cli::parse_version_info(rest) {
            Ok(parsed) => run(parsed, services, VERSION_INFO_FORMAT, json_requested),
            Err(error) => usage(VERSION_INFO_FORMAT, json_requested, &error),
        };
    }
    let json_requested = if cli::is_watch_invocation(argv) {
        has_flag(argv, &["--json"])
    } else {
        json_flagged(argv)
    };
    let help_requested = has_flag(argv, &["--help", "-h"]);
    if !help_requested
        && !cli::is_refusal_invocation(argv)
        && !matches!(
            argv.first().map(String::as_str),
            Some("run" | "cancel" | "resume")
        )
        && let Err(invalid) = services.resolve_state_root()
    {
        let error = UsageError {
            program: cli::PROGRAM.to_string(),
            message: invalid.message.to_string(),
        };
        return usage(CTL_FORMAT, json_requested, &error);
    }
    let flags = cli::CtlFlags {
        inventory: services.backend_inventory_supported(),
        reads: services.store_reads_supported(),
        recovery: services.recovery_supported(),
        control: services.control_supported(),
    };
    match cli::parse_ctl_flags(argv, flags) {
        Ok(parsed) => run(parsed, services, CTL_FORMAT, json_requested),
        Err(error) => usage(CTL_FORMAT, json_requested, &error),
    }
}
fn run(parsed: Parsed, services: &dyn CtlServices, format: &str, json_requested: bool) -> Outcome {
    match parsed {
        Parsed::LaunchSettle { json, .. } => super::settle_dispatch::run(
            services,
            json,
            "settle an uncertain launch",
            "Launch settlement is unavailable.",
        ),
        Parsed::ResourcesRelease { json } => super::settle_dispatch::run(
            services,
            json,
            "release a resource reservation",
            "Resource reservation release is unavailable.",
        ),
        Parsed::ResourcesRepair { json } => super::settle_dispatch::run(
            services,
            json,
            "repair the resource ledger",
            "Resource ledger repair is unavailable.",
        ),
        Parsed::Cleanup { json, scratch } => {
            let (verb, unavailable) = if scratch {
                (
                    "clean a shared scratch folder",
                    "Scratch cleanup is unavailable.",
                )
            } else {
                (
                    "remove a task or workflow worktree",
                    "Worktree removal is unavailable.",
                )
            };
            super::settle_dispatch::run(services, json, verb, unavailable)
        }
        Parsed::Run { json, request } => super::run_dispatch::run(services, &request, json),
        Parsed::Cancel { json, task_id } => {
            super::control_dispatch::cancel(services, &task_id, json)
        }
        Parsed::Resume {
            json,
            task_id,
            text,
        } => super::control_dispatch::resume(services, &task_id, text.as_deref(), json),
        Parsed::Register(args) => super::register_dispatch::run(services, &args),
        Parsed::Help(command) => super::cli_help::help_outcome(command, services),
        Parsed::Backends => super::cli_backends::run(services, json_requested),
        Parsed::VersionInfo { json } => version_info(services, json, format, json_requested),
        Parsed::StateInspect { json } => match services.resolve_state_root() {
            Ok(root) => {
                let result = render::inspection(&services.inspect(&root));
                Outcome::ok(if json {
                    render::line(&render::stamp(CTL_FORMAT, json!({"result": result})))
                } else {
                    render::pretty(&result)
                })
            }
            Err(invalid) => root_error(invalid, format, json_requested),
        },
        Parsed::StateRecover {
            json,
            operation_id,
            confirmation_token,
        } => match services.resolve_state_root() {
            Ok(root) => super::recover_dispatch::run(
                &root,
                &operation_id,
                &confirmation_token,
                json,
                services,
            ),
            Err(invalid) => root_error(invalid, format, json_requested),
        },
        Parsed::Workflow(args) => super::workflow_dispatch::run(services, &args),
        Parsed::McpAllowlist(args) => super::mcp_dispatch::run(services, &args),
        read => match services.resolve_state_root() {
            Ok(root) => read_dispatch::run_read(&read, &root, services, json_requested),
            Err(invalid) => root_error(invalid, format, json_requested),
        },
    }
}
fn version_info(services: &dyn CtlServices, json: bool, format: &str, requested: bool) -> Outcome {
    let root = match services.resolve_state_root() {
        Ok(root) => root,
        Err(invalid) => return root_error(invalid, format, requested),
    };
    if json {
        let document = render::version_info(
            &root,
            &services.host_identity(),
            services.store_reads_supported(),
            services.recovery_supported(),
            services.control_supported(),
            services.setup_supported(),
        );
        Outcome::ok(render::line(&document))
    } else {
        Outcome::ok(format!("{PROGRAM} {PRODUCT_VERSION}\n"))
    }
}
fn root_error(invalid: InvalidStateRoot, format: &str, json_requested: bool) -> Outcome {
    let program = if format == VERSION_INFO_FORMAT {
        cli::VERSION_PROGRAM
    } else {
        cli::PROGRAM
    };
    let error = UsageError {
        program: program.to_string(),
        message: invalid.message.to_string(),
    };
    usage(format, json_requested, &error)
}
