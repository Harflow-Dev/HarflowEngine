//! Owner start phase: intent and invitation admission, writer start, launch preparation.
use super::owner_retain::StartupStep;
use super::{
    Error, IntentReceiver, IntentSender, io, owner_runtime::Runtime, writer_slot::WriterSlot,
};
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest};
use hf_domain::{
    launch_options::{LaunchBackend, LaunchOptions, LaunchPlan, StdinPlan, StdinShape},
    ownership::OwnerClaim,
    task_launch::*,
    task_runtime::*,
};
use hf_interfaces::task_runtime::*;
use hf_platform::backend_launch::PathBackendDiscovery;
use std::{ffi::OsString, time::Duration};
impl Runtime {
    pub(super) fn initialize(&mut self) -> Result<(), Error> {
        let intent = self.receive_intent()?;
        self.intent = Some(intent.clone());
        let environment = self.admit_environment(&intent)?;
        self.start_writer(&intent)?;
        self.startup_step = Some(StartupStep::BackendPreparation);
        // T1 and raw readiness are positively acknowledged before any effectful probe.
        #[cfg(test)]
        super::seams::owner_hit(super::seams::OwnerPoint::AfterT1, self)?;
        let environment: Vec<_> = environment
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect();
        self.launch_agent(intent, environment)
    }
    /// The plan the declared launch and the received prompt determine, derived without any
    /// effect: argument vector, stdin shape and bytes, enforcement and the bound invocation
    /// digest must all agree with the invitation and the stored metadata, or the launch is
    /// refused before the writer starts and before any probe.
    fn derive_plan(
        &self,
        intent: &LaunchIntentCreate,
    ) -> Result<(LaunchPlan, Box<dyn BackendLaunchPlanner>), Error> {
        let v = self.entry.invitation();
        let (options, shape) = self.entry.admission.launch();
        let backend = self.entry.admission.backend();
        if matches!(backend, LaunchBackend::Claude(policy) if policy != self.prompt_policy) {
            return Err(Error::Refused);
        }
        let metadata = decode_metadata(&intent.metadata).map_err(|_| Error::Refused)?;
        let planner = stored_planner(backend, &metadata);
        let request = LaunchRequest {
            session: v.session.as_ref(),
            prompt: &intent.prompt,
            cwd: &v.cwd,
            options: &options,
        };
        let plan = planner.plan(&request).map_err(|_| Error::Refused)?;
        planner
            .verify(&request, &plan)
            .map_err(|_| Error::Refused)?;
        let template = plan.template().ok_or(Error::Refused)?;
        if plan.shape() != shape
            || super::invocation_digest_for(&options, shape, template) != v.invocation_digest
            || !metadata_agrees(metadata, &v.cwd, &options, shape, backend, planner.as_ref())
        {
            return Err(Error::Refused);
        }
        Ok((plan, planner))
    }
    /// Probes the backend and spawns the agent with exactly the derived plan, binding the
    /// executable identity.
    fn launch_agent(
        &mut self,
        intent: LaunchIntentCreate,
        environment: Vec<(OsString, OsString)>,
    ) -> Result<(), Error> {
        let v = self.entry.invitation().clone();
        let (plan, planner) = self.derive_plan(&intent)?;
        let backend = self.entry.admission.backend();
        self.discovery = Some(PathBackendDiscovery::new_pinned(
            super::launch_backend::program(backend),
            hf_storage::Sha256Digest,
            environment.clone(),
            v.backend.clone(),
        ));
        let spec = LaunchSpec {
            session_id: v.session.clone(),
            prompt: intent.prompt,
            cwd: v.cwd.clone(),
            launch: self.entry.admission.launch().0,
        };
        let preparation = hf_backends::backend_launch::prepare(
            &spec,
            self.discovery.as_mut().ok_or(Error::Refused)?,
            planner.as_ref(),
            super::launch_backend::version(backend),
            backend.name(),
            self.startup,
        );
        let prepared = match preparation {
            Ok(value) => value,
            Err(LaunchRefusal::UnsupportedVersion) => return super::not_started::owner(self),
            Err(_) => return Err(Error::Refused),
        };
        let input = match &plan.stdin {
            StdinPlan::Live(bytes) | StdinPlan::PipeOnce(bytes) => bytes.as_slice(),
            StdinPlan::Null => &[],
        };
        if prepared.executable.binary != v.backend
            || prepared.executable.version != v.expected_version
            || prepared.args != plan.args
            || stdin_shape(prepared.stdin) != plan.shape()
            || prepared.initial_input != input
        {
            return Err(Error::Refused);
        }
        self.spawn_agent(prepared, environment)
    }
    fn receive_intent(&mut self) -> Result<LaunchIntentCreate, Error> {
        let admission = self.entry.admission.clone();
        let mut receiver = IntentReceiver::new_admitted(self.entry.request(), admission)?;
        loop {
            let frame = io::receive(self.entry.channel(), self.startup)?;
            if io::payload(&frame)? == b"HFTI-END\x01" {
                break;
            }
            receiver.push(&frame)?;
        }
        receiver.finish()
    }
    fn admit_environment(
        &mut self,
        intent: &LaunchIntentCreate,
    ) -> Result<Vec<(String, String)>, Error> {
        let v = self.entry.invitation().clone();
        let environment = super::environment::receive_environment(
            self.entry.channel(),
            &v.environment_digest,
            self.startup,
        )?;
        if v.configuration_digest != self.entry.admission.configuration()?
            || v.expected_version != super::launch_backend::version(self.entry.admission.backend())
        {
            return Err(Error::Refused);
        }
        self.derive_plan(intent)?;
        Ok(environment)
    }
    fn start_writer(&mut self, intent: &LaunchIntentCreate) -> Result<(), Error> {
        let v = self.entry.invitation();
        let claim = OwnerClaim {
            owner: v.binding.operation.clone(),
            nonce: v.reservation.clone(),
            process: self.entry.identity().clone(),
        };
        self.writer = Some(WriterSlot::start(&self.entry, claim, self.startup)?);
        self.startup_step = Some(
            if self.writer.as_ref().is_some_and(WriterSlot::is_uncertain) {
                StartupStep::WriterAttach
            } else {
                StartupStep::WriterReady
            },
        );
        let deadline = self.startup;
        let ready = loop {
            if let Some(ready) = self.writer.as_mut().ok_or(Error::Refused)?.step(deadline)? {
                break ready;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        self.envelope = Some(WriterEnvelope {
            binding: ready.binding,
            owner: ready.owner,
            writer: ready.writer,
            revision: ready.revision,
            ownership_revision: ready.ownership_revision,
        });
        let startup = self.startup;
        self.startup_step = Some(StartupStep::IntentUpload);
        let mut sender = IntentSender::new(intent.clone())?;
        while let Some(frame) = sender.next_frame()? {
            io::send(self.writer_channel()?, frame, startup)?;
        }
        io::send(
            self.writer_channel()?,
            io::frame(b"HFTI-END\x01".to_vec()),
            startup,
        )?;
        self.startup_step = Some(StartupStep::RawReady);
        let ack = self.receive_ack(startup)?;
        if ack.envelope != *self.envelope.as_ref().ok_or(Error::Refused)?
            || ack.outcome != WriterOutcome::Plain
            || ack.source_binding.is_some()
            || ack.stdout_end != 0
            || ack.stderr_end != 0
            || ack.close_input
            || ack.terminal
        {
            return Err(Error::Refused);
        }
        Ok(())
    }
}
fn stdin_shape(stdin: PreparedStdin) -> StdinShape {
    match stdin {
        PreparedStdin::LivePipe => StdinShape::Live,
        PreparedStdin::PipeOnce => StdinShape::PipeOnce,
        PreparedStdin::Null => StdinShape::Positional,
    }
}
/// The stored launch metadata states exactly the declared launch and the enforcement the
/// backend discloses for it. Legacy launches carry none.
fn metadata_agrees(
    metadata: hf_interfaces::task_runtime::InitialLaunchMetadata,
    cwd: &str,
    options: &LaunchOptions,
    shape: StdinShape,
    backend: LaunchBackend,
    planner: &dyn BackendLaunchPlanner,
) -> bool {
    let Some(launch) = metadata.launch else {
        return options.is_legacy()
            && shape.is_live()
            && matches!(backend, LaunchBackend::Claude(policy) if policy.extension().is_none());
    };
    planner
        .enforcement(cwd, options)
        .is_ok_and(|e| launch.enforcement == e)
        && launch.options == *options
        && launch.shape == shape
        && launch.backend == backend
}

fn stored_planner(
    backend: LaunchBackend,
    metadata: &hf_interfaces::task_runtime::InitialLaunchMetadata,
) -> Box<dyn BackendLaunchPlanner> {
    let roots = metadata
        .launch
        .as_ref()
        .filter(|_| backend == LaunchBackend::Codex)
        .map(|launch| launch.enforcement.writable_roots.clone())
        .unwrap_or_default();
    super::launch_backend::planner(backend, roots)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hf_domain::{launch_options::Freedom, task_read::TaskId};

    #[test]
    fn codex_owner_rederives_enforcement_from_stored_roots_after_config_edit() {
        let backend = LaunchBackend::Codex;
        let options = LaunchOptions {
            freedom: Freedom::WriteInRepo,
            ..LaunchOptions::legacy()
        };
        let home = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("hf-owner-codex-config-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Cleanup(home);
        let config = scratch.0.join("config.toml");
        let environment = [("CODEX_HOME".into(), scratch.0.as_os_str().to_owned())];
        let enforcement = |root| {
            std::fs::write(
                &config,
                format!("[sandbox_workspace_write]\nwritable_roots = ['{root}']\n"),
            )
            .unwrap();
            let roots = super::super::dispatch_request::configured_roots(backend, &environment);
            super::super::launch_backend::planner(backend, roots)
                .enforcement("/repo", &options)
                .unwrap()
        };
        let original = enforcement("/before");
        assert_eq!(original.writable_roots.last().unwrap(), "/before");
        let metadata = InitialLaunchMetadata {
            task: TaskId::new("task".into()).unwrap(),
            session: None,
            repo: "/repo".into(),
            title: None,
            model: None,
            created_at: "2026-12-28T00:00:00Z".into(),
            caller_reference: "caller".into(),
            configuration_reference: "a".repeat(64),
            launch: Some(LaunchMetadata {
                options: options.clone(),
                shape: StdinShape::Positional,
                backend,
                enforcement: original.clone(),
            }),
        };
        assert_ne!(enforcement("/after"), original);
        let planner = stored_planner(backend, &metadata);
        assert!(metadata_agrees(
            metadata,
            "/repo",
            &options,
            StdinShape::Positional,
            backend,
            planner.as_ref()
        ));
    }
}
