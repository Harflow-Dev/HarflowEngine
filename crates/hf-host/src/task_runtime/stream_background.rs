//! Private background inventory and root-turn result debt.
use super::stream::Fault;
use hf_domain::task_lifecycle::ResultWitness;
use hf_interfaces::claude_ndjson::{BackgroundFrame, BackgroundKind};

#[derive(Default)]
pub(super) struct BackgroundState {
    tasks: Vec<Task>,
    foreground: Vec<Task>,
    active: bool,
    owed: bool,
    repeat_init_seen: bool,
    failure: Option<ResultWitness>,
    result: Option<(ResultWitness, Option<String>)>,
}
struct Task {
    id: String,
    update: Option<bool>,
    notification: Option<bool>,
    terminal_seen: bool,
}
impl BackgroundState {
    pub(super) fn repeat_init(&mut self) -> Result<(), Fault> {
        if self.result.is_none()
            || self.active
            || !self.owed
            || self.repeat_init_seen
            || !self.foreground.is_empty()
        {
            return Err(Fault::Malformed);
        }
        self.repeat_init_seen = true;
        Ok(())
    }
    pub(super) fn idle_result(&self) -> Option<(ResultWitness, Vec<String>)> {
        if self.active || self.owed || !self.foreground.is_empty() {
            return None;
        }
        let result = self.result.as_ref()?.0.clone();
        let mut ids: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| t.update.is_none() || t.notification.is_none())
            .map(|t| t.id.clone())
            .collect();
        ids.sort();
        Some((result, ids))
    }
    pub(super) fn activity(&mut self) {
        if !self.active {
            self.active = true;
            self.owed = false;
        }
    }
    pub(super) fn admit_result(&self) -> Result<(), Fault> {
        if self.result.is_some() && !self.active {
            return Err(Fault::Malformed);
        }
        Ok(())
    }
    pub(super) fn result(&mut self, witness: ResultWitness, summary: Option<String>) {
        if !witness.success {
            self.failure = Some(witness.clone());
        }
        self.active = false;
        self.result = Some((witness, summary));
    }
    #[cfg(test)]
    pub(super) fn provisional(&self) -> Option<(&ResultWitness, Option<&str>)> {
        if self.active
            || self.owed
            || !self.foreground.is_empty()
            || self
                .tasks
                .iter()
                .any(|t| t.update.is_none() || t.notification.is_none())
        {
            return None;
        }
        if let Some(failure) = &self.failure {
            return Some((failure, None));
        }
        self.result
            .as_ref()
            .map(|(result, summary)| (result, summary.as_deref()))
    }
    pub(super) fn observe(&mut self, frame: BackgroundFrame) -> Result<(), Fault> {
        if let BackgroundKind::Started { backgrounded } = frame.kind {
            if self
                .tasks
                .iter()
                .chain(&self.foreground)
                .any(|t| t.id == frame.task_id)
            {
                return Err(Fault::Malformed);
            }
            let inventory = if backgrounded {
                &mut self.tasks
            } else {
                &mut self.foreground
            };
            if inventory.len() >= 64 {
                return Err(Fault::Malformed);
            }
            inventory.push(Task {
                id: frame.task_id,
                update: None,
                notification: None,
                terminal_seen: false,
            });
            return Ok(());
        }
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == frame.task_id) {
            let first_notification =
                task.notification.is_none() && frame.kind == BackgroundKind::NotificationCompleted;
            apply(task, frame.kind)?;
            if first_notification {
                if !self.owed {
                    self.repeat_init_seen = false;
                }
                self.owed = true;
            }
            return Ok(());
        }
        let at = self
            .foreground
            .iter()
            .position(|t| t.id == frame.task_id)
            .ok_or(Fault::Malformed)?;
        apply(&mut self.foreground[at], frame.kind)?;
        if self.foreground[at].notification.is_some() {
            self.foreground.remove(at);
        }
        Ok(())
    }
}
fn apply(task: &mut Task, kind: BackgroundKind) -> Result<(), Fault> {
    let (update, value) = match kind {
        BackgroundKind::Progress if !task.terminal_seen => return Ok(()),
        BackgroundKind::UpdateCompleted => (true, true),
        BackgroundKind::UpdateKilled => (true, false),
        BackgroundKind::NotificationCompleted => (false, true),
        BackgroundKind::NotificationStopped => (false, false),
        _ => return Err(Fault::Malformed),
    };
    if task.update.is_some_and(|old| old != value)
        || task.notification.is_some_and(|old| old != value)
    {
        return Err(Fault::Malformed);
    }
    if update {
        task.update = Some(value);
    } else {
        task.notification = Some(value);
    }
    task.terminal_seen = true;
    Ok(())
}
