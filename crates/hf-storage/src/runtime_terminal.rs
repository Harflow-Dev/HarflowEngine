//! Typed final execution projection. This grants no workflow settlement or release.
use crate::{
    Error, EventAppend, Result, Store, TaskCreate, lifecycle_read, ownership_write,
    write_tx::{Publish, Stage},
};
use hf_application::{
    task_lifecycle::{
        CaptureProgress, DurableCaptureAdmission, DurableCaptureRequest, InitialProjectionFacts,
    },
    task_runtime::{TerminalAdmission, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    ownership::{Fence, Phase},
    process::ProcessExit,
    task_lifecycle::*,
};
use rusqlite::params;
use std::time::Instant;
enum TerminalCorrection<'a> {
    Stop(&'a dyn hf_application::task_runtime::IncidentalStopAdmission),
    Natural(&'a dyn hf_application::task_runtime::NaturalResultAdmission),
}
impl TerminalCorrection<'_> {
    fn admit(&self, current: &LifecycleEvidence, observation: &ExecutionObservation) -> Result<()> {
        match self {
            Self::Stop(admission) => {
                admission
                    .admit(current, observation)
                    .map_err(|_| Error::InvalidOwnership)?;
                crate::lifecycle_invariants::validate_incidental(&current.binding, observation)
            }
            Self::Natural(admission) => {
                admission
                    .admit(current, observation)
                    .map_err(|_| Error::InvalidOwnership)?;
                crate::lifecycle_invariants::validate_natural(&current.binding, observation)
            }
        }
    }
}
pub struct TerminalPublication<'a> {
    pub task: &'a TaskCreate,
    pub observation: &'a ExecutionObservation,
    pub event: &'a EventAppend,
    pub capture: &'a dyn DurableCaptureAdmission,
    pub settlement: &'a dyn TerminalAdmission,
    pub projection: &'a dyn TerminalProjectionValidator,
}
impl Store {
    pub fn publish_task_terminal(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        p: &TerminalPublication<'_>,
        deadline: Instant,
    ) -> Result<LifecycleEvidence> {
        self.publish_terminal(binding, fence, expected_revision, p, (None, None), deadline)?
            .ok_or(Error::InvalidOwnership)
    }
    pub fn publish_task_terminal_incidental(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        p: &TerminalPublication<'_>,
        incidental: &dyn hf_application::task_runtime::IncidentalStopAdmission,
        deadline: Instant,
    ) -> Result<Option<LifecycleEvidence>> {
        self.publish_terminal(
            binding,
            fence,
            expected_revision,
            p,
            (Some(TerminalCorrection::Stop(incidental)), None),
            deadline,
        )
    }
    pub fn publish_task_terminal_natural(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        p: &TerminalPublication<'_>,
        natural: &dyn hf_application::task_runtime::NaturalResultAdmission,
        deadline: Instant,
    ) -> Result<Option<LifecycleEvidence>> {
        self.publish_terminal(
            binding,
            fence,
            expected_revision,
            p,
            (Some(TerminalCorrection::Natural(natural)), None),
            deadline,
        )
    }
    pub fn publish_task_terminal_eof_result(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        p: &TerminalPublication<'_>,
        eof: &crate::runtime_eof_result::EofResultPublication<'_>,
        deadline: Instant,
    ) -> Result<LifecycleEvidence> {
        self.publish_terminal(
            binding,
            fence,
            expected_revision,
            p,
            (None, Some(eof)),
            deadline,
        )?
        .ok_or(Error::InvalidOwnership)
    }
    fn publish_terminal(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        p: &TerminalPublication<'_>,
        admissions: (
            Option<TerminalCorrection<'_>>,
            Option<&crate::runtime_eof_result::EofResultPublication<'_>>,
        ),
        deadline: Instant,
    ) -> Result<Option<LifecycleEvidence>> {
        let (correction, eof) = admissions;
        ownership_write::generation(self, &binding.generation)?;
        crate::event_writer::check_event(p.event)?;
        if p.event.kind != "task_finished"
            || p.event.body.len() > 16384
            || p.event.raw_len != p.event.body.len() as u64
        {
            return Err(Error::InvalidEventQuery);
        }
        self.write_unless(deadline,Publish::GenerationAndRevision,Some(Stage::OWNERSHIP),|tx|{
            let mut current=lifecycle_read::load(self,tx,binding)?.ok_or(Error::OwnershipConflict)?;
            ownership_write::fenced(&current.ownership,fence)?;
            if current.revision!=expected_revision || !matches!(current.ownership.phase,Phase::SpawnObserved|Phase::AcceptanceRecorded) {return Err(Error::StaleOwnership);}
            if let Some(admission) = &correction {
                if current.cancel.is_some() { return Err(Error::OwnershipConflict); }
                admission.admit(&current,p.observation)?;
                if crate::cancel_request::load(tx,binding)?.is_some() { return Ok(None); }
            }
            if let Some(eof) = eof {
                crate::runtime_eof_result::validate(tx, &current, p, eof)?;
            }
            // The stored launch metadata decides the launch-dependent members of the projection.
            let intent=crate::task_runtime::load(self,tx,binding)?.ok_or(Error::InvalidOwnership)?;
            validate(&current,p,&intent.create.metadata,correction.is_some(),eof.is_some() || matches!(correction,Some(TerminalCorrection::Natural(_))))?;
            let progress=|o:&ExecutionObservation|CaptureProgress {stdout_end:o.stdout_end,stderr_end:o.stderr_end,known_loss:o.capture_known_loss};
            p.capture.admit(&DurableCaptureRequest {binding,child:current.ownership.child.as_ref().ok_or(Error::InvalidOwnership)?,previous:progress(&current.observation),next:progress(p.observation)}).map_err(|_|Error::InvalidOwnership)?;
            p.settlement.admit(&current,p.observation).map_err(|_|Error::InvalidOwnership)?;
            let f=&p.task.facts;
            if p.task.prompt!=intent.create.prompt {return Err(Error::InvalidOwnership);}
            let immutable:(Option<String>,Option<String>,Option<String>,Option<String>)=tx.query_row("SELECT title,model,continuation_of,chain_root FROM task_facts WHERE id=?1 AND valid=1",[binding.task.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            if immutable!=(f.title.clone(),f.model.clone(),f.continuation_of.as_ref().map(|v|v.as_str().to_owned()),f.chain_root.clone()) {return Err(Error::InvalidOwnership);}

            let existing:(String,String,Option<String>,String,i64)=tx.query_row("SELECT backend,repo_path,session_id,started_at,started_at_us FROM task_facts WHERE id=?1 AND valid=1 AND status='running'",[binding.task.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
            if existing!=(f.backend.clone(),f.repo_path.clone(),f.session_id.clone(),f.started_at.clone(),f.started_at_us) {return Err(Error::InvalidOwnership);}
            if let Some(eof) = eof {
                crate::event_writer::append_in(tx,&binding.task,std::slice::from_ref(eof.usage),&hf_domain::event_read::LogFacts {task_status:Some(f.status.clone()),available:true,capture:hf_domain::event_read::CaptureState::ObservedTerminal,output_drained:Some(true),eof_finished_seq:None,within_grace:false},deadline)?;
            }
            crate::event_writer::append_in(tx,&binding.task,std::slice::from_ref(p.event),&hf_domain::event_read::LogFacts {task_status:Some(f.status.clone()),available:true,capture:hf_domain::event_read::CaptureState::ObservedTerminal,output_drained:Some(true),eof_finished_seq:Some(p.event.seq),within_grace:false},deadline)?;
            tx.execute("UPDATE event_streams SET task_status=?2,capture=2,drained=1,eof_seq=?3,grace=0 WHERE task=?1",params![binding.task.as_str(),f.status,p.event.seq as i64])?;
            tx.execute("UPDATE task_facts SET status=?2,exit_code=?3,finished_at=?4,finished_at_us=?5,output_drained=1 WHERE id=?1",params![binding.task.as_str(),f.status,f.exit_code,f.finished_at,f.finished_at_us])?;
            tx.execute("UPDATE task_headers SET active=0,recorded_status=?2,exited=1,drained=1,header=?3,status=?4 WHERE id=?1",params![binding.task.as_str(),f.status,p.task.header,p.task.status])?;
            current.observation=p.observation.clone();
            current.observation.normalized_event_bytes=current.observation.normalized_event_bytes.checked_add(p.event.raw_len+1+eof.map_or(0, |e| e.usage.raw_len+1)).filter(|n|*n<=64*1024*1024-65_536).ok_or(Error::LimitExceeded)?;
            current.revision=current.revision.checked_add(1).filter(|n|*n<=i64::MAX as u64).ok_or(Error::LimitExceeded)?;
            tx.execute("UPDATE lifecycle_records SET revision=?2,observation=?3 WHERE task=?1",params![binding.task.as_str(),current.revision as i64,crate::lifecycle_codec::encode(&current.observation)])?;
            Ok(Some(current))
        })
    }
}
fn validate(
    current: &LifecycleEvidence,
    p: &TerminalPublication<'_>,
    metadata: &[u8],
    incidental: bool,
    project_proposed: bool,
) -> Result<()> {
    if incidental {
        crate::lifecycle_invariants::validate_shape(&current.observation, p.observation)?;
    } else {
        crate::lifecycle_invariants::validate_observation(&current.observation, p.observation)?;
    }
    let o = p.observation;
    let f = &p.task.facts;
    let (exit, allowed) = terminal_outcome(current, o, incidental)?;
    if f.finished_at
        .as_deref()
        .and_then(hf_domain::timestamp::parse_micros)
        != f.finished_at_us
        || f.finished_at_us.is_some_and(|n| n < f.started_at_us)
        || !o.drained
        || !o.input_closed
        || f.id != current.binding.task
        || !allowed.contains(&f.status.as_str())
        || f.exit_code != Some(exit)
        || f.finished_at.is_none()
        || f.finished_at_us.is_none()
        || !f.output_drained
        || p.task.header.len() > crate::TASK_PROJECTION_BYTES
        || p.task.status.len() > crate::TASK_PROJECTION_BYTES
        || p.task.process.as_ref().is_none_or(|p| {
            p.start.as_ref() != current.ownership.child.as_ref()
                || current
                    .ownership
                    .child
                    .as_ref()
                    .is_none_or(|c| c.pid() != p.pid)
        })
    {
        return Err(Error::InvalidOwnership);
    }
    if project_proposed {
        let mut projected = current.clone();
        projected.observation = p.observation.clone();
        validate_projection(&projected, p, metadata, exit)
    } else {
        validate_projection(current, p, metadata, exit)
    }
}
fn terminal_outcome(
    current: &LifecycleEvidence,
    o: &ExecutionObservation,
    incidental: bool,
) -> Result<(i64, &'static [&'static str])> {
    let exit = match o.exit {
        ProcessExit::Code(code) => i64::from(code),
        ProcessExit::Signal(signal) => -i64::from(signal),
        ProcessExit::Unobserved => return Err(Error::InvalidOwnership),
    };
    if !incidental
        && current.cancel.is_none()
        && exit == 0
        && o.result.as_ref().is_some_and(|r| r.success)
        && o.obligation_witness
            .as_ref()
            .is_some_and(|w| w.observed_items.iter().any(|i| i.failed))
    {
        return Err(Error::InvalidOwnership);
    }
    // Outer guard only: a cancel allows cancelled alone; otherwise failed is always possible, completed needs
    // exit 0 and a success result, and timed_out needs a recorded result that did not succeed.
    let success = o.result.as_ref().map(|r| r.success);
    let allowed: &'static [&'static str] = match (current.cancel.is_some(), success) {
        (true, _) => &["cancelled"],
        (false, Some(true)) if exit == 0 => &["failed", "completed"],
        (false, Some(false)) => &["failed", "timed_out"],
        (false, _) => &["failed"],
    };
    Ok((exit, allowed))
}
fn validate_projection(
    current: &LifecycleEvidence,
    p: &TerminalPublication<'_>,
    metadata: &[u8],
    exit: i64,
) -> Result<()> {
    let f = &p.task.facts;
    p.projection
        .validate(
            current,
            &TerminalProjectionFacts {
                initial: InitialProjectionFacts {
                    task: &f.id,
                    backend: &f.backend,
                    repo_path: &f.repo_path,
                    session_id: f.session_id.as_deref(),
                    status: &f.status,
                    started_at: &f.started_at,
                    title: f.title.as_deref(),
                    model: f.model.as_deref(),
                    continuation_of: f.continuation_of.as_ref(),
                    chain_root: f.chain_root.as_deref(),
                },
                exit_code: exit,
                finished_at: f.finished_at.as_deref().ok_or(Error::InvalidOwnership)?,
                output_drained: true,
                launch_metadata: Some(metadata),
            },
            &p.task.header,
            &p.task.status,
            &p.event.body,
            p.event.seq,
        )
        .map_err(|_| Error::InvalidOwnership)
}
