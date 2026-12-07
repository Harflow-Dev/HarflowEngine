//! Private background inventory and root-turn result debt.
use super::stream::Fault;
use hf_domain::task_lifecycle::ResultWitness;
use hf_interfaces::claude_ndjson::{BackgroundFrame, BackgroundKind};

#[derive(Default)]
pub(super) struct BackgroundState {
    tasks: Vec<Task>,
    bindings: Vec<(String, Option<String>, Option<String>)>,
    stop_ineligible: bool,
    natural_ineligible: bool,
    foreground: Vec<Task>,
    active: bool,
    owed: bool,
    repeat_init_seen: bool,
    failure: Option<ResultWitness>,
    result: Option<(ResultWitness, Option<String>)>,
}
struct Task {
    id: String,
    run: Option<String>,
    tool: Option<String>,
    update: Option<bool>,
    notification: Option<bool>,
    terminal_seen: bool,
}
impl BackgroundState {
    pub(super) fn settled(&self, selected: &str) -> Option<(ResultWitness, Vec<(String, bool)>)> {
        if self.stop_ineligible || self.failure.is_some() || self.tasks.is_empty() {
            return None;
        }
        let (result, open) = self.idle_result()?;
        if !result.success || !open.is_empty() {
            return None;
        }
        let mut items = Vec::new();
        for task in &self.tasks {
            let success = task.update?;
            if task.notification != Some(success) || (!success && task.id != selected) {
                return None;
            }
            items.push((task.id.clone(), !success));
        }
        if items.iter().filter(|(_, failed)| *failed).count() != 1 {
            return None;
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        Some((result, items))
    }
    pub(super) fn naturally_settled(&self) -> Option<(ResultWitness, Vec<(String, bool)>)> {
        if self.stop_ineligible || self.natural_ineligible || self.failure.is_some() {
            return None;
        }
        let (result, open) = self.idle_result()?;
        if !result.success || !open.is_empty() {
            return None;
        }
        let mut items = Vec::new();
        for task in &self.tasks {
            if task.update != Some(true) || task.notification != Some(true) {
                return None;
            }
            items.push((task.id.clone(), false));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        Some((result, items))
    }
    pub(super) fn natural_summary(&self, result: &ResultWitness) -> Option<(&str, &ResultWitness)> {
        let (current, summary) = self.result.as_ref()?;
        if current != result || !current.success {
            return None;
        }
        Some((summary.as_deref()?, current))
    }
    pub(super) fn stop_bindings_valid(&self) -> bool {
        !self.stop_ineligible
    }

    pub(super) fn stop_target(&self, id: &str) -> Option<(String, String)> {
        if self.stop_ineligible {
            return None;
        }
        let task = self.tasks.iter().find(|t| t.id == id && !t.terminal_seen)?;
        let (run, tool) = (task.run.as_ref()?, task.tool.as_ref()?);
        if self
            .tasks
            .iter()
            .chain(&self.foreground)
            .any(|t| t.id != id && (t.run.as_ref() == Some(run) || t.tool.as_ref() == Some(tool)))
        {
            return None;
        }
        Some((run.clone(), tool.clone()))
    }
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
            if self.bindings.len() >= 128
                || self.bindings.iter().any(|(id, run, tool)| {
                    id == &frame.task_id
                        || frame
                            .run_id
                            .as_ref()
                            .is_some_and(|v| Some(v) == run.as_ref())
                        || frame
                            .tool_use_id
                            .as_ref()
                            .is_some_and(|v| Some(v) == tool.as_ref())
                })
            {
                self.stop_ineligible = true;
            }
            let inventory = if backgrounded {
                &mut self.tasks
            } else {
                &mut self.foreground
            };
            if inventory.len() >= 64 {
                return Err(Fault::Malformed);
            }
            if self.bindings.len() < 128 {
                self.bindings.push((
                    frame.task_id.clone(),
                    frame.run_id.clone(),
                    frame.tool_use_id.clone(),
                ));
            }
            inventory.push(Task {
                id: frame.task_id,
                run: frame.run_id,
                tool: frame.tool_use_id,
                update: None,
                notification: None,
                terminal_seen: false,
            });
            return Ok(());
        }
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == frame.task_id) {
            let first_notification =
                task.notification.is_none() && frame.kind == BackgroundKind::NotificationCompleted;
            self.stop_ineligible |= !binding_matches(task, &frame);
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
        self.stop_ineligible |= !binding_matches(&self.foreground[at], &frame);
        apply(&mut self.foreground[at], frame.kind)?;
        if self.foreground[at].notification.is_some() {
            self.natural_ineligible |= self.foreground[at].update != Some(true)
                || self.foreground[at].notification != Some(true);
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

fn binding_matches(task: &Task, frame: &BackgroundFrame) -> bool {
    !frame
        .run_id
        .as_ref()
        .is_some_and(|run| Some(run) != task.run.as_ref())
        && !frame
            .tool_use_id
            .as_ref()
            .is_some_and(|tool| Some(tool) != task.tool.as_ref())
}
