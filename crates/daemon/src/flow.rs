//! Continue and advance: the transitions
//! that move a paused task on, or bring a terminal task back.

use crate::log::Log;
use crate::tasks::{project_config, task_info_with_project};
use domain::text::quote;
use domain::instance::Env;
use domain::task::{Status, tmux_session_names};
use engine::scheduler::{ALREADY_TRACKED, Handle};
use proto::TaskInfo;
use std::path::PathBuf;
use store::{Store, Task};

/// What a continue request asks for.
pub(crate) struct ContinueRequest {
    pub(crate) task_id: i64,
    pub(crate) workflow: String,
    pub(crate) prompt: String,
    pub(crate) terminal_only: bool,
}

/// What continue and advance reach.
pub(crate) struct Flow<'a> {
    pub(crate) store: &'a Store,
    pub(crate) env: &'a Env,
    pub(crate) scheduler: &'a Handle,
    pub(crate) log: &'a Log,
    pub(crate) spawner: &'a engine::Spawner,
    pub(crate) verify_fix: &'a engine::VerifyFixHost,
    pub(crate) live: &'a engine::live::Live,
    pub(crate) slots: &'a engine::slots::Slots,
    pub(crate) checkout_locks: &'a engine::checkout_locks::CheckoutLocks,
    pub(crate) config_cache: &'a engine::config_cache::ConfigCache,
}

impl Flow<'_> {
    pub(crate) fn run_context(&self) -> engine::RunContext {
        let log = self.log.clone();
        engine::RunContext {
            store: self.store.clone(),
            env: self.env.clone(),
            log: std::sync::Arc::new(move |line: &str| log.line(line)),
            spawner: self.spawner.clone(),
            verify_fix: self.verify_fix.clone(),
            live: self.live.clone(),
            slots: self.slots.clone(),
            checkout_locks: self.checkout_locks.clone(),
            config_cache: self.config_cache.clone(),
        }
    }

    async fn reply(&self, task_id: i64) -> Result<TaskInfo, String> {
        let task = self
            .store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to load task after continue: {e}"))?;
        Ok(task_info_with_project(self.store, &task).await)
    }

    /// Continues a task.
    pub(crate) async fn continue_task(&self, req: ContinueRequest) -> Result<TaskInfo, String> {
        let task = self
            .store
            .get_task(req.task_id)
            .await
            .map_err(|e| format!("failed to get task: {e}"))?;
        // Checked before the paused routing, so a terminal-only caller never
        // takes the approval path.
        if req.terminal_only && !task.status.is_terminal() {
            return Err(format!(
                "task is not terminal (status: {}); only completed, failed or merge-failed tasks can be continued this way",
                task.status
            ));
        }
        if matches!(task.status, Status::AwaitingApproval | Status::Tmux) {
            self.continue_paused(task.id).await?;
            return self.reply(task.id).await;
        }
        if !task.status.is_terminal() {
            return Err(format!("task is not in a continuable state (status: {})", task.status));
        }
        if !req.workflow.is_empty() {
            if req.workflow.starts_with("dynamic:") && req.workflow != task.workflow {
                return Err(format!("workflow {} belongs to another task", quote(&req.workflow)));
            }
            let version = self.workflow_version(&task, &req.workflow).await?;
            self.store
                .reset_for_continue(task.id, req.workflow.clone(), version, req.prompt)
                .await
                .map_err(|e| format!("failed to reset task for continue: {e}"))?;
            self.log
                .line(&format!("Task #{} continuing with workflow {}", task.id, quote(&req.workflow)));
            return self.reply(task.id).await;
        }
        if task.status == Status::Failed {
            self.store
                .reset_at_cursor(task.id)
                .await
                .map_err(|e| format!("failed to reset task: {e}"))?;
            self.log
                .line(&format!("Task #{} retrying from step {}", task.id, task.step_index));
            return self.reply(task.id).await;
        }
        let slug = engine::tmux_session::start_continue_session(&self.run_context(), &task).await?;
        if !self
            .store
            .transition(task.id, task.status, Status::Tmux)
            .await
            .map_err(|e| format!("failed to update task status: {e}"))?
        {
            let now = self.store.get_task(task.id).await.map_err(|e| format!("failed to reload task: {e}"))?;
            return Err(format!("failed to update task status: task moved to {}", now.status));
        }
        self.log
            .line(&format!("Continue session started for task #{} (agent: {slug})", task.id));
        self.reply(task.id).await
    }

    /// The stored definition of `name` for the task's project. A name that
    /// does not resolve is rejected, as create rejects it; the
    /// dynamic definition of the task itself is kept. Re-resolving by name
    /// drops a task's `workflow_overlay`.
    async fn workflow_version(&self, task: &Task, name: &str) -> Result<Option<i64>, String> {
        if name == task.workflow && name.starts_with("dynamic:") {
            return Ok(task.workflow_version);
        }
        let project = self
            .store
            .get_project(task.project_id)
            .await
            .map_err(|e| format!("failed to get project context: {e}"))?;
        let workflow = project_config(self.env, PathBuf::from(&project.path))
            .await
            .and_then(|cfg| cfg.workflow(name).map(|wf| (wf, cfg.prompt_dirs)));
        let Some((workflow, prompt_dirs)) = workflow else {
            return Err(crate::messages::unknown_workflow(name, &project.path));
        };
        let snapshot = crate::tasks::with_includes(workflow, prompt_dirs)
            .await
            .snapshot()
            .map_err(|e| format!("failed to reset task for continue: {e}"))?;
        let id = self
            .store
            .save_workflow_version(snapshot)
            .await
            .map_err(|e| format!("failed to reset task for continue: {e}"))?;
        Ok(Some(id))
    }

    /// Resumes a task paused at an approval gate or a tmux step: kills its
    /// sessions and runs the workflow on from the cursor, which finalizes
    /// when no step remains.
    async fn continue_paused(&self, task_id: i64) -> Result<(), String> {
        let task = self
            .store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to reload task: {e}"))?;
        if !matches!(task.status, Status::AwaitingApproval | Status::Tmux) {
            return Err(format!("task is no longer paused (status: {})", task.status));
        }
        self.kill_sessions(&task).await;
        self.resume(&task, task.status, true).await
    }

    async fn kill_sessions(&self, task: &Task) {
        let Ok(project) = self.store.get_project(task.project_id).await else {
            return;
        };
        if let Err(e) = exec::tmux::kill_all(&tmux_session_names(&project.name, task.id, &task.slug)).await {
            self.log.line(&format!(
                "Warning: failed to kill tmux sessions for task #{}: {e}",
                task.id
            ));
        }
    }

    /// Moves a paused task to `running` and starts its run. A failed start
    /// puts the pause back unless a run already holds the task.
    async fn resume(&self, task: &Task, from: Status, stamp: bool) -> Result<(), String> {
        self.resume_to(task, from, Status::Running, stamp).await
    }

    /// Moves a paused task to `to` (`running`, or `finalizing` to run only
    /// finalization) and starts its run.
    async fn resume_to(&self, task: &Task, from: Status, to: Status, stamp: bool) -> Result<(), String> {
        if !self
            .store
            .transition(task.id, from, to)
            .await
            .map_err(|e| format!("failed to update task status: {e}"))?
        {
            let now = self.store.get_task(task.id).await.map_err(|e| format!("failed to reload task: {e}"))?;
            return Err(format!("task is no longer paused (status: {})", now.status));
        }
        // The paused tmux step ends at the release.
        if stamp && from == Status::Tmux {
            engine::record_paused_tmux_step_end(&self.run_context(), task).await;
        }
        if let Err(e) = self.scheduler.start(task.id, false).await {
            if e == ALREADY_TRACKED {
                self.log.line(&format!(
                    "Continue for task #{} found an agent already tracked; leaving status running",
                    task.id
                ));
            } else if let Err(rb) = self.store.transition(task.id, to, from).await {
                self.log.line(&format!(
                    "Warning: failed to roll back task #{} status to {from}: {rb}",
                    task.id
                ));
            }
            return Err(format!("failed to start agent: {e}"));
        }
        Ok(())
    }

    /// Advances a task paused on a tmux step and returns the outcome message.
    pub(crate) async fn advance(&self, task_id: i64) -> Result<String, String> {
        let task = self
            .store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to get task: {e}"))?;
        let outcome = self.advance_task(&task).await;
        if let Err(e) = &outcome {
            self.log.line(&format!("Advance failed for task #{}: {e}", task.id));
        }
        outcome
    }

    async fn advance_task(&self, task: &Task) -> Result<String, String> {
        let task = self
            .store
            .get_task(task.id)
            .await
            .map_err(|e| format!("failed to reload task: {e}"))?;
        if task.status != Status::Tmux {
            return Err(format!("task is not in tmux state (status: {})", task.status));
        }
        // A continue session on a finished task has no step left to run:
        // advancing it finalizes its work.
        let continued = task.completed_at.is_some();
        let more = !continued && self.has_more_steps(&task).await?;
        self.kill_sessions(&task).await;
        // Session restores counted against the finished tmux step never
        // count against the next one.
        if task.step_attempts > 0
            && let Err(e) = self.store.reset_step_attempts(task.id).await
        {
            self.log
                .line(&format!("Warning: failed to reset step attempts for task #{}: {e}", task.id));
        }
        engine::record_paused_tmux_step_end(&self.run_context(), &task).await;
        if !more && engine::fast_track_task(&self.run_context(), task.id).await? {
            return Ok(format!("task #{} fast-tracked to completed (no changes)", task.id));
        }
        if continued {
            self.resume_to(&task, Status::Tmux, Status::Finalizing, false).await?;
        } else {
            self.resume(&task, Status::Tmux, false).await?;
        }
        if more {
            Ok(format!("task #{} advancing to next step", task.id))
        } else {
            Ok(format!("task #{} finalizing", task.id))
        }
    }

    /// Whether a step remains after the paused one; the cursor already
    /// points past it. An unresolvable workflow stops the advance rather
    /// than finalizing.
    async fn has_more_steps(&self, task: &Task) -> Result<bool, String> {
        let unavailable = || {
            format!(
                "workflow {} is not available for this project (check the `workflows:` list in .sakusen.yml)",
                quote(&task.workflow)
            )
        };
        let workflow = match task.workflow_version {
            Some(version) => {
                let text = self.store.workflow_version(version).await.map_err(|e| e.to_string())?;
                config::Workflow::from_snapshot(&text)?
            }
            None => {
                let project = self
                    .store
                    .get_project(task.project_id)
                    .await
                    .map_err(|e| format!("failed to get project context: {e}"))?;
                project_config(self.env, PathBuf::from(project.path))
                    .await
                    .and_then(|cfg| cfg.workflow(&task.workflow))
                    .ok_or_else(unavailable)?
            }
        };
        let len = i64::try_from(workflow.steps.len()).unwrap_or(i64::MAX);
        Ok(task.step_index < len)
    }
}
