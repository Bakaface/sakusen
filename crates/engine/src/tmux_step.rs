//! A step on a tmux-mode agent: the agent starts in a detached session and the step returns at
//! once, pausing the task at `tmux`. Sentinels advance it later.

use crate::run::StepRun;
use crate::sentinel;
use crate::tasklog::stamp;
use domain::text::quote;
use domain::instance;
use domain::task::tmux_session_names;
use exec::tmux;

impl StepRun<'_> {
    /// Starts the step's session. The error is the step's failure message.
    pub(crate) async fn run_tmux(&self) -> Result<(), String> {
        let step = self.step;
        let (agent_ref, agent) = self.agent_for(step).map_err(|e| self.fail(&e))?;
        let prompt_text = self.render_prompt(step, &mut self.vars().await).await.map_err(|e| format!("step {}: {e}", quote(&step.name)))?;
        self.spawn_tmux(&agent_ref, &agent, &prompt_text).await.map_err(|e| self.fail(&e))
    }

    /// The spawn itself; the error is the bare cause.
    async fn spawn_tmux(&self, agent_ref: &str, agent: &config::Agent, prompt_text: &str) -> Result<(), String> {
        let step = &self.step.name;
        let t = self.task;
        if !tmux::available().await {
            return Err("tmux is not installed or not in PATH (required for tmux-mode agents)".to_owned());
        }
        let start_dir = self.start_dir().await?;
        let names = tmux_session_names(self.project_name, t.id, &t.slug);
        let session = names.first().cloned().unwrap_or_default();
        if let Err(e) = tmux::kill_all(&names).await {
            (self.ctx.log)(&format!("Warning: failed to kill stale tmux session for task #{}: {e}", t.id));
        }
        let dot = self.checkout.join(instance::PROJECT_DIR);
        let prompt_file = dot.join(format!("step-prompt-{step}.txt"));
        let script_file = dot.join(format!("run-step-{step}.sh"));
        let done_dir = sentinel::done_dir(self.checkout);
        if let Err(e) = tokio::fs::create_dir_all(&done_dir).await {
            (self.ctx.log)(&format!("Warning: failed to create step-done dir for task #{}: {e}", t.id));
        }
        // A marker left by an earlier pass must not advance the new session.
        sentinel::clear(self.checkout, step).await;
        tokio::fs::write(&prompt_file, prompt_text)
            .await
            .map_err(|e| format!("failed to write prompt file: {e}"))?;

        let mut env = agent.env.clone();
        env.extend(self.contract_env(step));
        env.insert("SAKUSEN_AGENT".to_owned(), agent_ref.to_owned());
        env.insert("SAKUSEN_PROMPT_FILE".to_owned(), prompt_file.to_string_lossy().into_owned());
        env.insert("SAKUSEN_DONE_DIR".to_owned(), done_dir.to_string_lossy().into_owned());
        env.insert("SAKUSEN_DONE_PREFIX".to_owned(), sentinel::prefix(step));
        let script = tmux::wrapper_script(&agent.command, &env);
        write_script(&script_file, &script)
            .await
            .map_err(|e| format!("failed to write wrapper script: {e}"))?;

        let setup = self.cfg.tmux_setup_for(Some(self.workflow));
        let script_arg = script_file.to_string_lossy();
        let command: Vec<&str> = if tmux::setup_places_agent(setup) { Vec::new() } else { vec!["bash", &script_arg] };
        tmux::create(&session, &start_dir, &command)
            .await
            .map_err(|e| format!("failed to create tmux session: {e}"))?;
        if !setup.is_empty() {
            let vars = tmux::SetupVars {
                session_name: &session,
                worktree_path: self.checkout,
                agent_command: &agent.command,
                run_agent: &script_file,
            };
            if let Err(e) = tmux::run_setup(setup, &start_dir, &vars).await {
                (self.ctx.log)(&format!("Warning: {e}"));
            }
        }
        let now = stamp();
        self.write_log(&[
            format!("{now} === Step: {step} (task #{}) ===", t.id),
            format!("{now} Tmux session {} initiated", quote(&session)),
            format!("{now} Attach with: sakusen attach {}", t.id),
        ])
        .await;
        (self.ctx.log)(&format!(
            "Tmux session {} started for task #{} step {} (attach with: sakusen attach {})",
            quote(&session),
            t.id,
            quote(step),
            t.id
        ));
        Ok(())
    }
}

/// Writes an executable script.
pub(crate) async fn write_script(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::write(path, content).await?;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await
}

/// What a monitor tick found for a task paused at `tmux`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// Nothing to do.
    Wait,
    /// A turn-end sentinel was seen and consumed: the agent is parked at its prompt, and the task
    /// stays paused.
    AtPrompt,
    /// The paused step's turn ended: the sentinels are consumed and the task should advance.
    Advance,
}

/// Checks the paused step's sentinels, recording the session id each reports. A human or `advance:
/// explicit` step has its sentinels consumed and stays paused; an ad-hoc session's sentinels are
/// recorded and consumed under its own label.
pub async fn check_paused(ctx: &crate::RunContext, task: &store::Task) -> Result<Tick, String> {
    if task.worktree_path.is_empty() {
        return Ok(Tick::Wait);
    }
    let project = ctx.store.get_project(task.project_id).await.map_err(|e| e.to_string())?;
    let cfg = crate::run::load_config(&ctx.env, std::path::Path::new(&project.path)).await?;
    let checkout = std::path::Path::new(&task.worktree_path);
    let workflow = crate::run::task_workflow(&ctx.store, task, &cfg).await.ok();
    let paused = workflow.as_ref().and_then(|w| {
        usize::try_from(task.step_index)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| w.steps.get(i))
            .filter(|s| cfg.step_is_tmux(w, s))
    });
    let Some(step) = paused else {
        let mut tick = Tick::Wait;
        for label in crate::tmux_session::AD_HOC_LABELS {
            if crate::tmux_session::record_sentinel_session(ctx, task, checkout, label).await {
                sentinel::clear(checkout, label).await;
                tick = Tick::AtPrompt;
            }
        }
        return Ok(tick);
    };
    let seen = crate::tmux_session::record_sentinel_session(ctx, task, checkout, &step.name).await;
    if step.human || step.advance == "explicit" {
        sentinel::clear(checkout, &step.name).await;
        return Ok(if seen { Tick::AtPrompt } else { Tick::Wait });
    }
    if !seen {
        return Ok(Tick::Wait);
    }
    if block_error_turn(ctx, task, checkout, std::path::Path::new(&project.path), &step.name).await {
        return Ok(Tick::AtPrompt);
    }
    sentinel::clear(checkout, &step.name).await;
    (ctx.log)(&format!(
        "Task #{}: auto-advancing via step-done sentinel (step {} done)",
        task.id,
        quote(&step.name)
    ));
    Ok(Tick::Advance)
}

/// Holds back the advance when the transcript the step's sentinel names shows the turn ended on an
/// API or usage-limit error: the sentinel is consumed, the error and its class are recorded and the
/// task stays paused. Returns whether it blocked.
async fn block_error_turn(
    ctx: &crate::RunContext,
    task: &store::Task,
    checkout: &std::path::Path,
    root: &std::path::Path,
    step: &str,
) -> bool {
    let Some((_, payload)) = sentinel::latest(checkout, step).await else {
        return false;
    };
    if payload.transcript_path.is_empty() {
        return false;
    }
    let path = std::path::Path::new(&payload.transcript_path);
    let Some(f) = crate::failure::transcript_error_turn(path, jiff::Timestamp::now()).await else {
        return false;
    };
    sentinel::clear(checkout, step).await;
    let class = f.class.as_str();
    let tlog = crate::tasklog::TaskLog {
        path: instance::repo_logs_dir(root).join(task.id.to_string()).join("task.log"),
    };
    let line = format!(
        "Step {} ended on an error turn ({class}): {}; not auto-advancing",
        quote(step),
        f.reason
    );
    if let Err(e) = tlog.line(&line).await {
        (ctx.log)(&format!("Warning: failed to write task log for task #{}: {e}", task.id));
    }
    let message = format!("{class} error turn in step {}: {}", quote(step), f.reason);
    if let Err(e) = ctx.store.set_error_message(task.id, message).await {
        (ctx.log)(&format!("Warning: failed to record error turn for task #{}: {e}", task.id));
    }
    if let Err(e) = ctx.store.set_failure_class(task.id, class.to_owned()).await {
        (ctx.log)(&format!("Warning: failed to record failure class for task #{}: {e}", task.id));
    }
    (ctx.log)(&format!(
        "Task #{}: step {} ended on a {class} error turn, not auto-advancing: {}",
        task.id,
        quote(step),
        f.reason
    ));
    true
}

/// Stamps the paused tmux step's completion time at gate release. Headless steps, unresolvable
/// workflows and tasks that already have their own completion time are left alone; a failure is
/// only logged.
pub async fn record_paused_tmux_step_end(ctx: &crate::RunContext, task: &store::Task) {
    if task.completed_at.is_some() {
        return;
    }
    let Ok(project) = ctx.store.get_project(task.project_id).await else {
        return;
    };
    let Ok(cfg) = crate::run::load_config(&ctx.env, std::path::Path::new(&project.path)).await else {
        return;
    };
    let Ok(workflow) = crate::run::task_workflow(&ctx.store, task, &cfg).await else {
        return;
    };
    let paused = usize::try_from(task.step_index)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| workflow.steps.get(i));
    let Some(step) = paused.filter(|s| cfg.step_is_tmux(&workflow, s)) else {
        return;
    };
    if let Err(e) = ctx.store.stamp_step_completed_at(task.id, step.name.clone()).await {
        (ctx.log)(&format!(
            "Warning: failed to record end of tmux step {} for task #{}: {e}",
            quote(&step.name),
            task.id
        ));
    }
}
