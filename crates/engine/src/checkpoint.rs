//! Checkpoint commits of a worktree task's steps. Best-effort: a failure is logged and never fails
//! the step.

use crate::run::RunContext;
use crate::tasklog::{TaskLog, stamp};
use config::{Config, Workflow};
use domain::text::quote;
use std::path::Path;
use store::Task;

/// The raw output capture, never a reason to commit.
const OUTPUT_LOG: &str = ".sakusen-output.log";

/// Where a checkpoint is taken.
pub(crate) struct Checkpoint<'a> {
    pub ctx: &'a RunContext,
    pub cfg: &'a Config,
    pub task: &'a Task,
    pub checkout: &'a Path,
    pub tlog: &'a TaskLog,
}

impl Checkpoint<'_> {
    fn enabled(&self) -> bool {
        self.task.worktree && !self.task.worktree_path.is_empty() && self.cfg.git.checkpoint_commits
    }

    /// The checkpoint of a step that succeeded; tmux steps get none.
    pub(crate) async fn step(&self, step: &str, tmux: bool) {
        if tmux || !self.enabled() {
            return;
        }
        self.commit(step, false).await;
    }

    /// Commits a dirty worktree before the step at the task's cursor runs
    /// again after an interruption: its record is still running, or its
    /// headless session is still open.
    pub(crate) async fn interrupted(&self, workflow: &Workflow) {
        if !self.enabled() {
            return;
        }
        let Some(step) = usize::try_from(self.task.step_index)
            .ok()
            .and_then(|i| workflow.steps.get(i))
        else {
            return;
        };
        if self.cfg.step_is_tmux(workflow, step) {
            return;
        }
        let store = &self.ctx.store;
        let id = self.task.id;
        let running = match store.step_rows(id).await {
            Ok(rows) => rows.get(&step.name).is_some_and(|r| r.status == "running"),
            Err(e) => {
                (self.ctx.log)(&format!("Warning: failed to read step rows for task #{id}: {e}"));
                false
            }
        };
        let open = running
            || match store.headless_session(id, step.name.clone()).await {
                Ok(session) => session.is_some_and(|s| !s.completed),
                Err(e) => {
                    (self.ctx.log)(&format!(
                        "Warning: failed to read headless session for step {} of task #{id}: {e}",
                        quote(&step.name)
                    ));
                    false
                }
            };
        if open {
            self.commit(&step.name, true).await;
        }
    }

    async fn commit(&self, step: &str, interrupted: bool) {
        let id = self.task.id;
        let warn = |e: String| (self.ctx.log)(&format!("Warning: checkpoint for step {} of task #{id}: {e}", quote(step)));
        match exec::git::dirty_paths(self.checkout, &[OUTPUT_LOG]).await {
            Ok(paths) if paths.is_empty() => return,
            Ok(_) => {}
            Err(e) => return warn(e),
        }
        let mut message = format!("{}{step}", exec::git::checkpoint_prefix(id));
        if interrupted {
            message.push_str(" interrupted");
        }
        if let Err(e) = exec::git::commit_all(self.checkout, &message).await {
            (self.ctx.log)(&format!(
                "Warning: checkpoint commit for step {} of task #{id} failed: {e}",
                quote(step)
            ));
            return;
        }
        let hash = exec::git::head(self.checkout).await.unwrap_or_else(|e| {
            warn(e);
            String::new()
        });
        let short: String = hash.chars().take(7).collect();
        let suffix = if interrupted { " (interrupted)" } else { "" };
        let line = format!("{} === Step {step}: checkpoint commit {short}{suffix} ===", stamp());
        if let Err(e) = self.tlog.raw(&[line]).await {
            (self.ctx.log)(&format!("Warning: failed to write task log for task #{id}: {e}"));
        }
    }
}
