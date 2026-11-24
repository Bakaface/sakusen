//! Interactive tmux sessions outside a step launch: resolving how a task's session would come back,
//! restoring it at startup and on wake, and recording the agent session a turn-end sentinel
//! reports.

use crate::run::{load_config, task_workflow};
use crate::sentinel;
use config::{Agent, AgentMode, Config};
use domain::text::quote;
use domain::instance;
use domain::task::tmux_session_names;
use exec::tmux;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use store::{Task, TmuxChat};

/// The labels of interactive sessions with no owning workflow step:
/// continuing a terminal task and `tmux-direct` tasks.
pub const AD_HOC_LABELS: [&str; 2] = ["continue", "tmux-direct"];

/// The agent an ad-hoc session runs when the default agent is not a
/// tmux-mode one.
const INTERACTIVE_AGENT: &str = "claude-tmux";

/// How a tmux task's session would be (re)created.
#[derive(Debug, Clone)]
pub struct ResumeTarget {
    /// The step name, or the ad-hoc label, scoping the session's files,
    /// sentinels and chat row.
    pub label: String,
    /// Whether `label` names the workflow step the task is paused on.
    pub is_step: bool,
    pub slug: String,
    pub agent: Agent,
    /// The conversation a resume would continue.
    pub chat: Option<TmuxChat>,
    /// Whether `chat` came from the label-scoped lookup rather than the
    /// any-step fallback.
    pub scoped: bool,
}

impl ResumeTarget {
    /// Whether spawning would resume the recorded conversation.
    pub fn resumable(&self) -> bool {
        self.chat.as_ref().is_some_and(|c| !c.session_id.is_empty()) && !self.agent.resume_command.is_empty()
    }
}

fn is_tmux(agent: &Agent) -> bool {
    agent.effective_mode() == Some(AgentMode::Tmux)
}

/// The agent of an ad-hoc session: the default agent when it is tmux-mode,
/// else `claude-tmux`.
fn interactive_agent(cfg: &Config) -> Result<(String, Agent), String> {
    let default = if cfg.default_agent.is_empty() { config::IMPLICIT_AGENT } else { cfg.default_agent.as_str() };
    for slug in [default, INTERACTIVE_AGENT] {
        if let Some(agent) = cfg.resolve_agent(slug).filter(|a| is_tmux(a)) {
            return Ok((slug.to_owned(), agent.clone()));
        }
    }
    Err(format!(
        "no interactive (tmux-mode) agent configured: define a tmux-mode agent under `agents:` (conventionally {}) or point `default_agent:` at one; run `sakusen init` in a fresh project to scaffold defaults",
        quote(INTERACTIVE_AGENT)
    ))
}

/// A task's project root and configuration.
async fn project_config(ctx: &crate::RunContext, task: &Task) -> Result<(String, PathBuf, Config), String> {
    let project = ctx
        .store
        .get_project(task.project_id)
        .await
        .map_err(|e| format!("failed to get project context: {e}"))?;
    let root = PathBuf::from(&project.path);
    let cfg = load_config(&ctx.env, &root).await?;
    Ok((project.name, root, cfg))
}

/// The tmux setup command for a session of `task`: its workflow's when it has one, else the
/// project's.
async fn task_setup_command(ctx: &crate::RunContext, task: &Task, cfg: &Config) -> String {
    let workflow = if task.workflow.is_empty() { None } else { task_workflow(&ctx.store, task, cfg).await.ok() };
    cfg.tmux_setup_for(workflow.as_ref()).to_owned()
}

/// The workflow tmux step the task is paused on, if any.
async fn paused_tmux_step(ctx: &crate::RunContext, task: &Task, cfg: &Config) -> Option<(config::Workflow, config::Step)> {
    let workflow = task_workflow(&ctx.store, task, cfg).await.ok()?;
    let step = usize::try_from(task.step_index)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| workflow.steps.get(i))
        .filter(|s| cfg.step_is_tmux(&workflow, s))
        .cloned()?;
    Some((workflow, step))
}

async fn resolve_with(ctx: &crate::RunContext, task: &Task, cfg: &Config) -> Result<ResumeTarget, String> {
    let (label, is_step, slug, agent) = match paused_tmux_step(ctx, task, cfg).await {
        Some((workflow, step)) => {
            let slug = cfg.step_agent_ref(&workflow, &step);
            let agent = cfg.resolve_agent(&slug).cloned().ok_or_else(|| config::no_agent_configured(&slug))?;
            (step.name, true, slug, agent)
        }
        None => {
            let (slug, agent) = interactive_agent(cfg)?;
            (AD_HOC_LABELS[0].to_owned(), false, slug, agent)
        }
    };
    let mut target = ResumeTarget { label, is_step, slug, agent, chat: None, scoped: false };
    let scoped = if is_step {
        ctx.store.tmux_chat(task.id, target.label.clone()).await
    } else {
        ctx.store
            .latest_tmux_chat(task.id, Some(AD_HOC_LABELS.iter().map(|s| (*s).to_owned()).collect()))
            .await
    };
    match scoped {
        Ok(Some(chat)) => {
            if !is_step {
                target.label.clone_from(&chat.step);
            }
            target.chat = Some(chat);
            target.scoped = true;
            return Ok(target);
        }
        Ok(None) => {}
        Err(e) => (ctx.log)(&format!("Warning: failed to look up chat for task #{}: {e}", task.id)),
    }
    match ctx.store.latest_tmux_chat(task.id, None).await {
        Ok(chat) => target.chat = chat,
        Err(e) => (ctx.log)(&format!("Warning: failed to look up chat for task #{}: {e}", task.id)),
    }
    Ok(target)
}

/// Works out how a tmux task's session would be (re)created from the
/// current configuration: the one resolver behind restore, wake and
/// hibernation eligibility.
pub async fn resolve_resume(ctx: &crate::RunContext, task: &Task) -> Result<ResumeTarget, String> {
    let (_, _, cfg) = project_config(ctx, task).await?;
    resolve_with(ctx, task, &cfg).await
}

/// The live session of a task, if any.
pub async fn live_session(ctx: &crate::RunContext, task: &Task) -> Option<String> {
    let project = ctx.store.get_project(task.project_id).await.ok()?;
    tmux::find_session(&tmux_session_names(&project.name, task.id, &task.slug)).await
}

/// An autonomous tmux step the daemon supervises.
#[derive(Debug, Clone)]
pub struct Supervised {
    /// The paused step's name.
    pub step: String,
    /// The step's resolved retry policy, which spaces and caps restores.
    pub policy: config::RetryPolicy,
    /// The step's resolved idle limit; zero disables the idle check.
    pub idle_timeout: std::time::Duration,
}

/// The supervised step of a task paused at `tmux` on a workflow tmux step
/// that is neither `human` nor `advance: explicit`, when the task is not
/// hibernated. Ad-hoc sessions have no such step.
pub async fn supervised_step(ctx: &crate::RunContext, task: &Task) -> Option<Supervised> {
    if task.status != domain::task::Status::Tmux || task.hibernated_at.is_some() || task.completed_at.is_some() {
        return None;
    }
    let (_, _, cfg) = project_config(ctx, task).await.ok()?;
    let (workflow, step) = paused_tmux_step(ctx, task, &cfg).await?;
    if step.human || step.advance == "explicit" {
        return None;
    }
    Some(Supervised {
        policy: cfg.step_retry(&workflow, &step),
        idle_timeout: cfg.step_idle_timeout(&workflow, &step),
        step: step.name,
    })
}

/// Appends one stamped line to a task's log under its project root. A
/// failure is reported through the context's log.
pub async fn task_log_line(ctx: &crate::RunContext, task: &Task, text: &str) {
    let Ok(project) = ctx.store.get_project(task.project_id).await else {
        return;
    };
    let log = crate::tasklog::TaskLog {
        path: instance::repo_logs_dir(Path::new(&project.path)).join(task.id.to_string()).join("task.log"),
    };
    if let Err(e) = log.line(text).await {
        (ctx.log)(&format!("Warning: failed to write task log for task #{}: {e}", task.id));
    }
}

/// What a restore did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// A session already existed; nothing was spawned.
    AlreadyLive,
    /// The recorded conversation was resumed.
    Resumed,
    /// A fresh agent session started.
    Fresh,
}

/// Recreates a tmux task's missing session. With `require_scoped`, only a chat scoped to the
/// session's label is resumed. Existing sentinels are kept. The error is the bare cause.
pub async fn restore_session(ctx: &crate::RunContext, task: &Task, require_scoped: bool) -> Result<Restored, String> {
    let (project_name, root, cfg) = project_config(ctx, task).await?;
    let checkout = if task.worktree_path.is_empty() { root.clone() } else { PathBuf::from(&task.worktree_path) };
    if !tokio::fs::metadata(&checkout).await.is_ok_and(|m| m.is_dir()) {
        return Err(format!("worktree path does not exist: {}", task.worktree_path));
    }
    let names = tmux_session_names(&project_name, task.id, &task.slug);
    if tmux::find_session(&names).await.is_some() {
        (ctx.log)(&format!("Tmux session already exists for task #{}, skipping restore", task.id));
        return Ok(Restored::AlreadyLive);
    }
    let mut target = resolve_with(ctx, task, &cfg).await?;
    if require_scoped && !target.scoped {
        target.chat = None;
    }
    let prompt = if target.is_step {
        let file = checkout.join(instance::PROJECT_DIR).join(format!("step-prompt-{}.txt", target.label));
        tokio::fs::read_to_string(file).await.unwrap_or_default()
    } else {
        String::new()
    };
    let setup = task_setup_command(ctx, task, &cfg).await;
    let spawn = Interactive {
        task,
        root: &root,
        checkout: &checkout,
        names: &names,
        setup: &setup,
        prompt: &prompt,
        target: &target,
    };
    let resumed = spawn.run(ctx).await?;
    Ok(if resumed { Restored::Resumed } else { Restored::Fresh })
}

/// One interactive session spawn.
struct Interactive<'a> {
    task: &'a Task,
    root: &'a Path,
    checkout: &'a Path,
    names: &'a [String],
    setup: &'a str,
    prompt: &'a str,
    target: &'a ResumeTarget,
}

impl Interactive<'_> {
    /// Spawns the session; reports whether it resumes a conversation.
    async fn run(&self, ctx: &crate::RunContext) -> Result<bool, String> {
        if !tmux::available().await {
            return Err("tmux is not installed or not in PATH".to_owned());
        }
        let t = self.task;
        let start_dir = if t.workdir.is_empty() {
            self.checkout.to_path_buf()
        } else {
            let dir = self.checkout.join(&t.workdir);
            if !tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir()) {
                return Err(format!("workdir {}: {} does not exist", quote(&t.workdir), dir.display()));
            }
            dir
        };
        if let Err(e) = tmux::kill_all(self.names).await {
            (ctx.log)(&format!("Warning: failed to kill stale tmux session for task #{}: {e}", t.id));
        }
        let dot = self.checkout.join(instance::PROJECT_DIR);
        tokio::fs::create_dir_all(&dot)
            .await
            .map_err(|e| format!("failed to create sakusen dir: {e}"))?;
        let label = sentinel::prefix(&self.target.label);
        let prompt_file = dot.join(format!("session-prompt-{label}.txt"));
        let script_file = dot.join(format!("run-{label}.sh"));
        tokio::fs::write(&prompt_file, self.prompt)
            .await
            .map_err(|e| format!("failed to write prompt file: {e}"))?;
        let done_dir = sentinel::done_dir(self.checkout);
        if let Err(e) = tokio::fs::create_dir_all(&done_dir).await {
            (ctx.log)(&format!("Warning: failed to create step-done dir for task #{}: {e}", t.id));
        }

        let mut contract = BTreeMap::new();
        let mut set = |k: &str, v: String| {
            contract.insert(k.to_owned(), v);
        };
        set("SAKUSEN_TASK_ID", t.id.to_string());
        set("SAKUSEN_STEP", self.target.label.clone());
        set("SAKUSEN_WORKTREE", self.checkout.to_string_lossy().into_owned());
        set("SAKUSEN_PROJECT_PATH", self.root.to_string_lossy().into_owned());
        set("SAKUSEN_PURPOSE", "step".to_owned());
        set("SAKUSEN_AGENT", self.target.slug.clone());
        set("SAKUSEN_PROMPT_FILE", prompt_file.to_string_lossy().into_owned());
        set("SAKUSEN_DONE_DIR", done_dir.to_string_lossy().into_owned());
        set("SAKUSEN_DONE_PREFIX", label.clone());
        if let Some(track) = t.track_id {
            set("SAKUSEN_TRACK_ID", track.to_string());
        }
        let agent = &self.target.agent;
        let mut command = agent.command.as_str();
        let mut resumed = false;
        if let Some(chat) = self.target.chat.as_ref().filter(|c| !c.session_id.is_empty())
            && !agent.resume_command.is_empty()
        {
            command = agent.resume_command.as_str();
            contract.insert("SAKUSEN_SESSION_ID".to_owned(), chat.session_id.clone());
            resumed = true;
        }
        let mut env = agent.env.clone();
        env.extend(contract);
        let script = tmux::wrapper_script(command, &env);
        crate::tmux_step::write_script(&script_file, &script)
            .await
            .map_err(|e| format!("failed to write wrapper script: {e}"))?;

        let session = self.names.first().cloned().unwrap_or_default();
        let script_arg = script_file.to_string_lossy();
        let args: Vec<&str> = if tmux::setup_places_agent(self.setup) { Vec::new() } else { vec!["bash", &script_arg] };
        tmux::create(&session, &start_dir, &args)
            .await
            .map_err(|e| format!("failed to create tmux session: {e}"))?;
        if !self.setup.is_empty() {
            let vars = tmux::SetupVars {
                session_name: &session,
                worktree_path: self.checkout,
                agent_command: command,
                run_agent: &script_file,
            };
            if let Err(e) = tmux::run_setup(self.setup, &start_dir, &vars).await {
                (ctx.log)(&format!("Warning: tmux setup command failed for task #{}: {e}", t.id));
            }
        }
        Ok(resumed)
    }
}

/// Records the session id the label's newest turn-end sentinel reports; returns whether a sentinel
/// exists.
pub(crate) async fn record_sentinel_session(ctx: &crate::RunContext, task: &Task, checkout: &Path, label: &str) -> bool {
    let Some((_, payload)) = sentinel::latest(checkout, label).await else {
        return false;
    };
    if payload.session_id.is_empty() {
        return true;
    }
    let existing = ctx.store.tmux_chat(task.id, label.to_owned()).await.ok().flatten();
    if existing.as_ref().is_some_and(|c| c.session_id == payload.session_id) {
        return true;
    }
    if let Err(e) = ctx
        .store
        .set_tmux_chat_session(task.id, label.to_owned(), payload.session_id.clone())
        .await
    {
        (ctx.log)(&format!(
            "Warning: failed to record sentinel session for task #{} step {}: {e}",
            task.id,
            quote(label)
        ));
        return true;
    }
    if let Some(old) = existing.filter(|c| !c.session_id.is_empty()) {
        (ctx.log)(&format!(
            "Task #{} step {}: corrected chat session {} -> {} from turn-end sentinel",
            task.id,
            quote(label),
            quote(&old.session_id),
            quote(&payload.session_id)
        ));
    }
    true
}

/// The initial prompt of a continue session.
fn continue_prompt(task: &Task) -> String {
    let mut prompt = format!(
        "# Continue Task #{}: {}\n\nYou are continuing work on a previously completed task.\n\n## Task Description\n\n{}\n\n",
        task.id, task.title, task.input
    );
    if !task.context.is_empty() {
        prompt.push_str("## Previous Context\n\n");
        prompt.push_str(&task.context);
        prompt.push_str("\n\n");
    }
    prompt.push_str("The user wants to continue working on this task. Help them with whatever they need.\n");
    prompt
}

/// Starts an interactive session labelled `continue` on a completed or merge-failed task,
/// recreating its worktree when needed. Returns the agent's reference. The caller moves the task to
/// `tmux`.
pub async fn start_continue_session(ctx: &crate::RunContext, task: &Task) -> Result<String, String> {
    start_ad_hoc(ctx, task, AD_HOC_LABELS[0], &continue_prompt(task))
        .await
        .map_err(|e| format!("failed to start continue session: {e}"))
}

/// Starts the `tmux-direct` session of a task that skips its workflow, with the trimmed input as
/// the initial prompt. Returns the agent's reference. The caller moves the task to `tmux`.
pub async fn start_direct_session(ctx: &crate::RunContext, task: &Task) -> Result<String, String> {
    start_ad_hoc(ctx, task, AD_HOC_LABELS[1], task.input.trim())
        .await
        .map_err(|e| format!("failed to start tmux-direct session: {e}"))
}

/// Ensures the task's worktree and spawns an ad-hoc interactive session
/// under `label` running the interactive agent.
async fn start_ad_hoc(ctx: &crate::RunContext, task: &Task, label: &str, prompt: &str) -> Result<String, String> {
    if !tmux::available().await {
        return Err("tmux is not installed or not in PATH".to_owned());
    }
    let (project_name, root, cfg) = project_config(ctx, task).await?;
    let (checkout, created) = crate::run::prepare_workspace(&ctx.store, task, &cfg, &root)
        .await
        .map_err(|e| format!("failed to ensure worktree for task #{}: {e}", task.id))?;
    if created {
        // An unresolvable workflow leaves the project-level values.
        let workflow = task_workflow(&ctx.store, task, &cfg)
            .await
            .unwrap_or_else(|_| config::Workflow::builtin());
        crate::run::populate_recreated(ctx, &cfg, &workflow, &root, &checkout).await;
    }
    let (slug, agent) = interactive_agent(&cfg)?;
    let target = ResumeTarget {
        label: label.to_owned(),
        is_step: false,
        slug: slug.clone(),
        agent,
        chat: None,
        scoped: false,
    };
    let names = tmux_session_names(&project_name, task.id, &task.slug);
    // A marker left by an earlier session must not count for this one.
    sentinel::clear(&checkout, &target.label).await;
    let spawn = Interactive {
        task,
        root: &root,
        checkout: &checkout,
        names: &names,
        setup: &task_setup_command(ctx, task, &cfg).await,
        prompt,
        target: &target,
    };
    spawn.run(ctx).await?;
    Ok(slug)
}
