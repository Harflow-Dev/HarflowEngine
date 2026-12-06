//! Optional dispatcher diagnostics run after authorization and visible selection.
use super::{ReadError, TaskSnapshotPort, TaskView, gate::Observer};
use hf_domain::{
    ctl::{
        caller::IdentityVerdict,
        task_projection::is_unobserved,
        task_rows::{DispatchObservation, ProcessRecord},
    },
    process::ProcessIdentity,
};

pub(super) fn enrich(
    snapshot: &dyn TaskSnapshotPort,
    observer: &mut Observer<'_>,
    responder: &Option<ProcessIdentity>,
    view: &mut TaskView,
    detailed: bool,
) -> Result<(), ReadError> {
    let origin = snapshot.dispatch_origin(&view.record.facts.id)?;
    let origin_state = if detailed {
        origin.as_ref().map(|origin| {
            if responder.as_ref() == Some(origin) {
                IdentityVerdict::Alive
            } else if !is_unobserved(&view.record.facts.status, view.record.facts.exit_code) {
                IdentityVerdict::Undecidable
            } else {
                observer.verdict(Some(&ProcessRecord {
                    pid: origin.pid(),
                    start: Some(origin.clone()),
                }))
            }
        })
    } else {
        None
    };
    view.observation = Some(DispatchObservation {
        origin,
        responder: responder.clone(),
        origin_state,
    });
    Ok(())
}

pub(super) fn page(
    snapshot: &dyn TaskSnapshotPort,
    observer: &mut Observer<'_>,
    responder: &Option<ProcessIdentity>,
    page: &mut super::PageOut,
) -> Result<(), ReadError> {
    for view in page.items.iter_mut().chain(&mut page.related) {
        enrich(snapshot, observer, responder, view, false)?;
    }
    Ok(())
}
