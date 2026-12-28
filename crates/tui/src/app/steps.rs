//! Step output and retry chords, the priority picker and selection dialogs.

use super::visual::BulkAction;
use super::{App, Effect, PRIORITIES, PRIORITY_HINT, Screen, Viewer};
use crate::selector::{self, Kind, Outcome, Selector};
use crate::steps;
use crate::style;
use domain::text::quote;
use proto::StepInfo;
use proto::task::TaskInfo;

/// Statuses `r` retries from.
pub(super) fn retryable(t: &TaskInfo) -> bool {
    matches!(t.status.as_str(), "failed" | "merge-failed" | "completed" | "tmux")
}

/// Whether `M` applies to `t`.
pub(super) fn retry_mergeable(t: &TaskInfo) -> bool {
    t.status == "merge-failed"
}

/// Whether `R` applies to `t`.
pub(super) fn revertable(t: &TaskInfo) -> bool {
    matches!(t.status.as_str(), "completed" | "failed")
}

impl App {
    /// `oa` and `ea`: load the shown task's steps.
    pub(super) fn open_steps(&mut self, action: &'static str) -> Effect {
        let Some(task_id) = self.shown_task().map(|t| t.id) else {
            return Effect::None;
        };
        if !self.connected {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        Effect::LoadSteps { task_id, action }
    }

    /// The steps arrived: a single openable step opens
    /// directly, otherwise the picker shows them all.
    pub(crate) fn steps_loaded(&mut self, task_id: i64, action: &str, result: Result<Vec<StepInfo>, String>) -> Effect {
        let steps = match result {
            Ok(s) if s.is_empty() => {
                self.fail(format!("task #{task_id} has no workflow steps"));
                return Effect::None;
            }
            Ok(s) => s,
            Err(e) => {
                self.fail(format!("failed to get task steps: {e}"));
                return Effect::None;
            }
        };
        if action == "retry" {
            return self.retry_steps_loaded(task_id, steps);
        }
        self.task_steps = steps;
        let openable: Vec<&StepInfo> = self.task_steps.iter().filter(|s| steps::openable(s)).collect();
        if let [only] = openable.as_slice()
            && (action == "view" || steps::editable(only))
        {
            let name = only.name.clone();
            return self.step_action(task_id, &name, action);
        }
        self.selector = Some(steps::picker(task_id, &self.task_steps, action));
        Effect::None
    }

    /// `r`: a finished or paused task loads its steps.
    pub(super) fn retry_selected(&mut self) -> Effect {
        let Some(t) = self.list.selected() else {
            return Effect::None;
        };
        if !self.connected || !retryable(t) {
            return Effect::None;
        }
        Effect::LoadSteps { task_id: t.id, action: "retry" }
    }

    /// The retry steps arrived: one top-level step retries at
    /// once, several open the `Retry From Step` picker.
    fn retry_steps_loaded(&mut self, task_id: i64, steps: Vec<StepInfo>) -> Effect {
        self.task_steps = steps::top_level(steps);
        if let [only] = self.task_steps.as_slice() {
            return Effect::Retry { task_id, step: only.name.clone() };
        }
        let current = self.list.all_tasks.iter().find(|t| t.id == task_id).map(|t| t.current_step.clone()).unwrap_or_default();
        self.selector = Some(steps::retry_picker(task_id, &current, &self.task_steps));
        Effect::None
    }

    /// `p`: the priority picker, its cursor on `low`.
    pub(super) fn open_priority(&mut self) {
        let Some(t) = self.list.selected() else {
            return;
        };
        if !self.connected {
            return;
        }
        let rows = PRIORITIES
            .iter()
            .map(|p| selector::Row {
                label: (*p).to_owned(),
                description: String::new(),
                style: style::priority_fn(p),
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::new(Kind::Priority, "Select Priority", rows, PRIORITY_HINT, t.id, ""));
    }

    /// Views or edits a step's output.
    fn step_action(&mut self, task_id: i64, name: &str, action: &str) -> Effect {
        let Some(step) = self.task_steps.iter().find(|s| s.name == name) else {
            self.fail(format!("step {} not found", quote(name)));
            return Effect::None;
        };
        if action == "edit" {
            if !steps::editable(step) {
                self.set_status(&format!("step {} is not editable yet", quote(name)), 3);
                return Effect::None;
            }
            return Effect::EditStepOutput { task_id, step: name.to_owned(), value: step.output.clone() };
        }
        let viewer = Viewer::new("Step Output", name, steps::body(step), steps::editable(step), task_id);
        self.screen = Screen::Viewer(viewer);
        Effect::None
    }

    /// A step's output was saved: the step counts as
    /// completed and the viewer shows the new text.
    pub(crate) fn step_output_saved(&mut self, name: &str, output: &str) {
        if let Some(step) = self.task_steps.iter_mut().find(|s| s.name == name) {
            step.output = output.to_owned();
            step.status = "completed".to_owned();
            if let Screen::Viewer(v) = &mut self.screen
                && v.heading == "Step Output"
                && v.name == name
            {
                v.body = output.to_owned();
                v.editable = !output.is_empty();
            }
        }
        self.set_status(&format!("step {} output saved · already-run steps won't see this", quote(name)), 4);
    }

    /// Keys of an open selection dialog.
    pub(super) fn selector_key(&mut self, key: &str) -> Effect {
        let Some(sel) = self.selector.as_mut() else {
            return Effect::None;
        };
        match sel.key(key) {
            Outcome::None => Effect::None,
            Outcome::Cancelled => {
                self.selector = None;
                self.pending = None;
                Effect::None
            }
            Outcome::Chosen => {
                let (kind, task_id, cursor) = (sel.kind, sel.task_id, sel.cursor);
                // A filterable dialog's choice is its row's label.
                let action = if matches!(kind, Kind::Workflow | Kind::WorkflowView | Kind::Build | Kind::Routine | Kind::Branch | Kind::Commit) {
                    sel.current_label().unwrap_or_default().to_owned()
                } else {
                    sel.action.clone()
                };
                self.selector = None;
                match kind {
                    Kind::StepOutput => {
                        let name = self.task_steps.get(cursor).map(|s| s.name.clone()).unwrap_or_default();
                        self.step_action(task_id, &name, &action)
                    }
                    Kind::RetryStep => {
                        let step = self.task_steps.get(cursor).map(|s| s.name.clone()).unwrap_or_default();
                        Effect::Retry { task_id, step }
                    }
                    Kind::Priority => {
                        let priority = PRIORITIES.get(cursor).copied().unwrap_or_default().to_owned();
                        if self.list.visual_range().is_some() {
                            self.start_bulk(BulkAction::Priority(priority));
                            return Effect::None;
                        }
                        Effect::SetPriority { task_id, priority }
                    }
                    Kind::Workflow => self.launch_workflow(&action),
                    Kind::WorkflowView => {
                        self.show_workflow(&action);
                        Effect::None
                    }
                    Kind::Routine => self.launch_routine(&action),
                    Kind::Branch => Effect::CreateBranchTask(action),
                    Kind::Commit => match self.commit_of(&action) {
                        Some(sha) => Effect::LoadDiff { task_id, commit: Some(sha) },
                        None => Effect::None,
                    },
                    Kind::SaveTo | Kind::OpenInclude | Kind::OpenFile | Kind::Build => self.pending_chosen(cursor, action),
                    Kind::Pick => Effect::None,
                }
            }
        }
    }
}
