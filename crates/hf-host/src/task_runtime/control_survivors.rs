//! The reporting read that follows a committed cancel request.
use super::control::Control;
use hf_application::ctl::{task_control::ControlTarget, task_reads::reporting_binding};
use hf_domain::survivor::ReportingBinding;

impl Control<'_> {
    /// Reads the binding of the canonical target in a fresh snapshot behind the status
    /// guard, then confirms the held root was not replaced. A refusal, a failed read or a
    /// replaced root omits the report; the committed cancel is never failed by it.
    pub(super) fn read_reporting(&self, target: &ControlTarget) -> Option<ReportingBinding> {
        let reads = (self.reads?)()?;
        let binding = reporting_binding(&reads, self.root, &target.id).ok()??;
        self.hold.borrow().as_ref()?.revalidate().ok()?;
        Some(binding)
    }
}
