//! The tmux monitor: the one owner of live tmux session state. At startup it restores the
//! sessions of tasks paused at `tmux`. Every tick it reads each session's pane activity,
//! checks the paused step's turn-end sentinels and advances the task on one, supervises
//! autonomous tmux steps, then runs the hibernation passes. Wake requests come in as
//! commands.

use crate::log::Log;
use domain::task::Status;
use engine::scheduler::Handle;
use domain::text::quote;
use engine::tmux_session::{self, Restored, Supervised};
use exec::headless::{Reading, clock_jump};
use engine::{RunContext, Tick};
use jiff::Timestamp;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use store::{Store, Task, TaskFilter};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How often the monitor ticks.
const TICK: Duration = Duration::from_secs(2);

/// Lines of scrollback captured with the visible pane.
const SCROLLBACK: u32 = 50;

/// Identical captures in a row before a pane reads idle.
const STABLE_THRESHOLD: u32 = 6;

/// How long a session must have been idle before the cap reclaims it.
const CAP_MIN_IDLE: Duration = Duration::from_secs(30 * 60);

/// The daemon's own hibernation settings; zero disables.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Settings {
    pub(crate) hibernate_after: Duration,
    pub(crate) max_live_sessions: usize,
}

/// A pane's activity reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activity {
    Unknown,
    Wip,
    Idle,
}

impl Activity {
    fn as_str(self) -> &'static str {
        match self {
            Activity::Unknown => "unknown",
            Activity::Wip => "wip",
            Activity::Idle => "idle",
        }
    }
}

/// What the monitor tracks for one task's live session. Held in memory
/// only, so a restart starts every idle period afresh.
#[derive(Debug)]
struct Tracked {
    session: String,
    last: Option<Vec<String>>,
    stable: u32,
    activity: Activity,
    idle_since: Option<Instant>,
    /// A turn-end sentinel parked the agent at its prompt.
    at_prompt: bool,
    /// Restored at startup: marked at its prompt on its first idle reading.
    at_prompt_on_idle: bool,
}

impl Tracked {
    fn new(session: String) -> Self {
        Tracked {
            session,
            last: None,
            stable: 0,
            activity: Activity::Unknown,
            idle_since: None,
            at_prompt: false,
            at_prompt_on_idle: false,
        }
    }

    /// Folds one capture in; returns the activity when it changed.
    fn observe(&mut self, lines: Vec<String>) -> Option<Activity> {
        if self.last.as_ref() == Some(&lines) {
            self.stable += 1;
        } else {
            self.stable = 1;
            self.last = Some(lines);
        }
        let activity = if self.stable >= STABLE_THRESHOLD { Activity::Idle } else { Activity::Wip };
        if activity == self.activity {
            return None;
        }
        let previous = self.activity;
        self.activity = activity;
        if activity == Activity::Idle {
            self.idle_since = Some(Instant::now());
            if self.at_prompt_on_idle {
                self.at_prompt = true;
                self.at_prompt_on_idle = false;
            }
        } else {
            self.idle_since = None;
            // An idle pane repainting means a turn is in flight; the first
            // reading of a session is no such transition.
            if previous == Activity::Idle {
                self.at_prompt = false;
            }
        }
        Some(activity)
    }
}

/// The supervision state of one autonomous tmux step, in memory only. It
/// restarts when the paused step changes.
#[derive(Debug)]
struct Supervision {
    step: String,
    /// The last activity: a `wip` reading, a turn-end sentinel, or the
    /// session's start or restore.
    activity_at: std::time::Instant,
    prev_tick: Reading,
    last_restore_at: Option<std::time::Instant>,
    restore_delay: Duration,
    /// The idle line was logged for the current idle period.
    idle_logged: bool,
}

impl Supervision {
    fn new(step: &str, now: Reading) -> Self {
        Supervision {
            step: step.to_owned(),
            activity_at: now.mono(),
            prev_tick: now,
            last_restore_at: None,
            restore_delay: Duration::ZERO,
            idle_logged: false,
        }
    }
}

/// A request to the monitor.
enum Command {
    /// Wakes a tmux task whose session is missing.
    Wake {
        task_id: i64,
        reply: oneshot::Sender<Result<String, String>>,
    },
}

/// The handle requests reach the monitor through.
#[derive(Clone)]
pub(crate) struct MonitorHandle {
    tx: mpsc::Sender<Command>,
}

impl MonitorHandle {
    /// Wakes a task's session and replies once it exists.
    pub(crate) async fn wake(&self, task_id: i64) -> Result<String, String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Wake { task_id, reply })
            .await
            .map_err(|_| "daemon is shutting down".to_owned())?;
        rx.await.map_err(|_| "daemon is shutting down".to_owned())?
    }
}

/// The monitor's inbox.
pub(crate) struct Inbox {
    rx: mpsc::Receiver<Command>,
}

/// A connected handle and inbox.
pub(crate) fn channel() -> (MonitorHandle, Inbox) {
    let (tx, rx) = mpsc::channel(16);
    (MonitorHandle { tx }, Inbox { rx })
}

struct Monitor {
    ctx: RunContext,
    scheduler: Handle,
    log: Log,
    settings: Settings,
    tracked: BTreeMap<i64, Tracked>,
    supervised: BTreeMap<i64, Supervision>,
}

/// Runs the monitor until `cancel` fires.
pub(crate) async fn run(
    ctx: RunContext,
    scheduler: Handle,
    log: Log,
    settings: Settings,
    cancel: CancellationToken,
    inbox: Inbox,
) {
    let mut inbox = inbox.rx;
    let mut m = Monitor {
        ctx,
        scheduler,
        log,
        settings,
        tracked: BTreeMap::new(),
        supervised: BTreeMap::new(),
    };
    m.restore_at_startup().await;
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            _ = ticker.tick() => m.tick(&cancel).await,
            Some(cmd) = inbox.recv() => match cmd {
                Command::Wake { task_id, reply } => {
                    let outcome = m.wake(task_id).await;
                    if let Err(e) = &outcome {
                        m.log.line(&format!("Wake failed for task #{task_id}: {e}"));
                    }
                    let _sent = reply.send(outcome);
                }
            },
        }
    }
}

impl Monitor {
    /// Restores every `tmux` task's session except hibernated ones.
    async fn restore_at_startup(&mut self) {
        let Ok(tasks) = self.ctx.store.list_tasks(TaskFilter::All).await else {
            return;
        };
        let mut restore = Vec::new();
        for task in tasks.into_iter().filter(|t| t.status == Status::Tmux) {
            if task.hibernated_at.is_some() {
                self.log.line(&format!(
                    "Task #{} is hibernated; leaving its tmux session down until attach",
                    task.id
                ));
                continue;
            }
            restore.push(task);
        }
        if restore.is_empty() || !exec::tmux::available().await {
            return;
        }
        for task in restore {
            match tmux_session::restore_session(&self.ctx, &task, false).await {
                Err(e) => self.log.line(&format!("Failed to restore tmux session for task #{}: {e}", task.id)),
                Ok(Restored::Resumed) => {
                    if let Some(session) = tmux_session::live_session(&self.ctx, &task).await {
                        let mut tracked = Tracked::new(session);
                        tracked.at_prompt_on_idle = true;
                        self.tracked.insert(task.id, tracked);
                    }
                    self.log.line(&format!(
                        "Restored tmux session for task #{} (auto-resumed previous agent session)",
                        task.id
                    ));
                }
                Ok(Restored::Fresh) => self.log.line(&format!(
                    "Restored tmux session for task #{} (no resumable agent session; started fresh)",
                    task.id
                )),
                Ok(Restored::AlreadyLive) => {}
            }
        }
    }

    async fn tick(&mut self, cancel: &CancellationToken) {
        let tasks = match self.ctx.store.list_tasks(TaskFilter::All).await {
            Ok(tasks) => tasks,
            Err(e) => {
                self.log.line(&format!("tmux monitor: failed to list tasks: {e}"));
                return;
            }
        };
        let in_tmux: BTreeSet<i64> = tasks.iter().filter(|t| t.status == Status::Tmux).map(|t| t.id).collect();
        self.tracked.retain(|id, _| in_tmux.contains(id));
        self.supervised.retain(|id, _| in_tmux.contains(id));
        let tmux_ok = !in_tmux.is_empty() && exec::tmux::available().await;
        let mut live = Vec::new();
        for task in tasks.into_iter().filter(|t| t.status == Status::Tmux) {
            if cancel.is_cancelled() {
                return;
            }
            if let Some(session) = tmux_session::live_session(&self.ctx, &task).await {
                self.observe(&task, session).await;
                if self.tracked.get(&task.id).is_some_and(|t| t.activity == Activity::Wip) {
                    self.note_activity(task.id);
                }
                live.push(task.clone());
            } else if tmux_ok && tmux_session::supervised_step(&self.ctx, &task).await.is_some() {
                self.restore(task.id, "vanished", false).await;
                continue;
            }
            self.check_sentinels(&task).await;
            if tmux_ok && !cancel.is_cancelled() {
                self.check_idle(task.id).await;
            }
        }
        self.hibernate_passes(live).await;
    }

    /// Records activity of a supervised session.
    fn note_activity(&mut self, task_id: i64) {
        if let Some(s) = self.supervised.get_mut(&task_id) {
            s.activity_at = std::time::Instant::now();
            s.idle_logged = false;
        }
    }

    /// The task's supervision state, restarted when the paused step
    /// changed since it was last seen.
    fn supervision(&mut self, task_id: i64, step: &str, now: Reading) -> &mut Supervision {
        let entry = self.supervised.entry(task_id).or_insert_with(|| Supervision::new(step, now));
        if entry.step != step {
            *entry = Supervision::new(step, now);
        }
        entry
    }

    /// Logs one line to the daemon log and the task log.
    async fn both_logs(&self, task: &Task, line: &str) {
        self.log.line(&format!("Task #{}: {line}", task.id));
        tmux_session::task_log_line(&self.ctx, task, line).await;
    }

    /// Recreates the session of a supervised step, killing the live one
    /// first with `kill`; `reason` completes `tmux session for step <s> …`.
    /// Each restore is one attempt of the step under its retry policy,
    /// spaced by its backoff; past `max_attempts` restores the task fails.
    async fn restore(&mut self, task_id: i64, reason: &str, kill: bool) {
        let Ok(task) = self.ctx.store.get_task(task_id).await else {
            return;
        };
        let Some(Supervised { step, policy, .. }) = tmux_session::supervised_step(&self.ctx, &task).await else {
            return;
        };
        let entry = self.supervision(task.id, &step, Reading::now());
        if entry
            .last_restore_at
            .is_some_and(|at| at.elapsed() < entry.restore_delay)
        {
            return;
        }
        let session = tmux_session::live_session(&self.ctx, &task).await;
        let runs = policy.max_attempts.saturating_add(1);
        if task.step_attempts >= policy.max_attempts {
            let msg = format!(
                "tmux session for step {} {reason}; giving up after {} attempts",
                quote(&step),
                task.step_attempts.saturating_add(1)
            );
            if let Some(session) = &session
                && let Err(e) = exec::tmux::kill(session).await
            {
                self.log
                    .line(&format!("Warning: failed to kill tmux session for task #{}: {e}", task.id));
            }
            self.fail(&task, &msg).await;
            return;
        }
        let attempts = match self.ctx.store.increment_tmux_step_attempts(task.id).await {
            Ok(Some(n)) => n,
            Ok(None) => return,
            Err(e) => {
                self.log
                    .line(&format!("Warning: failed to count tmux restore for task #{}: {e}", task.id));
                return;
            }
        };
        if kill
            && let Some(session) = &session
            && let Err(e) = exec::tmux::kill(session).await
            && exec::tmux::exists(session).await
        {
            self.log
                .line(&format!("Warning: failed to kill idle tmux session for task #{}: {e}", task.id));
        }
        let restored = tmux_session::restore_session(&self.ctx, &task, true).await;
        let suffix = if matches!(restored, Ok(Restored::Resumed)) { ", resuming session" } else { "" };
        let line = format!(
            "tmux session for step {} {reason}; restoring (attempt {attempts}/{runs}{suffix})",
            quote(&step)
        );
        self.both_logs(&task, &line).await;
        if let Err(e) = restored {
            self.log.line(&format!(
                "Task #{}: failed to restore tmux session for step {}: {e}",
                task.id,
                quote(&step)
            ));
            tmux_session::task_log_line(
                &self.ctx,
                &task,
                &format!("Failed to restore tmux session for step {}: {e}", quote(&step)),
            )
            .await;
        }
        let now = Reading::now();
        let entry = self.supervision(task.id, &step, now);
        entry.last_restore_at = Some(now.mono());
        entry.restore_delay = policy.next_delay(u32::try_from(attempts).unwrap_or(u32::MAX), engine::failure::jitter());
        entry.activity_at = now.mono();
        entry.prev_tick = now;
        entry.idle_logged = false;
        // The new session's pane is read afresh.
        self.tracked.remove(&task.id);
    }

    /// Fails a supervised task through the ordinary failure path: the
    /// error is written, its dependents fail with it and the failure is
    /// notified.
    async fn fail(&self, task: &Task, msg: &str) {
        self.both_logs(task, msg).await;
        match self.ctx.store.fail_task(task.id, msg.to_owned()).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                self.log.line(&format!("Failed to record the end of task #{}: {e}", task.id));
                return;
            }
        }
        match self.ctx.store.fail_dependents(task.id).await {
            Ok(failed) => {
                for dep in failed {
                    self.log
                        .line(&format!("Failed task #{dep}: cascaded from failed task #{}", task.id));
                }
            }
            Err(e) => self.log.line(&format!(
                "Warning: failed to cascade failure of task #{} to its dependents: {e}",
                task.id
            )),
        }
        // After the cascade, so the all-tasks check counts it.
        engine::task_failed(&self.ctx, task.id).await;
    }

    /// Restarts a supervised session idle for its step's `idle_timeout`
    /// when a step-scoped conversation can be resumed; otherwise leaves it
    /// running and says so once per idle period. A step parked on an error
    /// turn is left alone. A detected sleep restarts the idle timer.
    async fn check_idle(&mut self, task_id: i64) {
        let Ok(task) = self.ctx.store.get_task(task_id).await else {
            return;
        };
        let Some(sup) = tmux_session::supervised_step(&self.ctx, &task).await else {
            return;
        };
        let now = Reading::now();
        let entry = self.supervision(task.id, &sup.step, now);
        let jump = clock_jump(entry.prev_tick, now);
        if jump.is_some() {
            entry.activity_at = now.mono();
        }
        entry.prev_tick = now;
        let idle_for = now.mono().saturating_duration_since(entry.activity_at);
        let idle_logged = entry.idle_logged;
        if let Some(d) = jump {
            let rounded = Duration::from_secs(d.as_secs().saturating_add(u64::from(d.subsec_millis() >= 500)));
            let line = format!(
                "detected clock jump of {} (sleep?); resetting idle timer",
                domain::duration::format(rounded)
            );
            self.both_logs(&task, &line).await;
        }
        if sup.idle_timeout.is_zero() || idle_for < sup.idle_timeout || !task.last_failure_class.is_empty() {
            return;
        }
        if let Ok(target) = tmux_session::resolve_resume(&self.ctx, &task).await
            && target.scoped
            && target.resumable()
        {
            let reason = format!("idle for {} (idle timeout)", domain::duration::format(sup.idle_timeout));
            self.restore(task.id, &reason, true).await;
            return;
        }
        if idle_logged {
            return;
        }
        if let Some(s) = self.supervised.get_mut(&task.id) {
            s.idle_logged = true;
        }
        let line = format!(
            "idle timeout reached for step {} but no resumable session; leaving it running",
            quote(&sup.step)
        );
        self.both_logs(&task, &line).await;
    }

    /// Reads the pane and records an activity change.
    async fn observe(&mut self, task: &Task, session: String) {
        let lines = match exec::tmux::capture_pane(&session, SCROLLBACK).await {
            Ok(lines) if !lines.is_empty() => lines,
            _ => return,
        };
        let tracked = self.tracked.entry(task.id).or_insert_with(|| Tracked::new(session.clone()));
        if tracked.session != session {
            *tracked = Tracked::new(session);
        }
        let Some(activity) = tracked.observe(lines) else {
            return;
        };
        self.log
            .line(&format!("Task #{} tmux activity changed to: {}", task.id, activity.as_str()));
        if let Err(e) = self.ctx.store.set_tmux_activity(task.id, activity.as_str().to_owned()).await {
            self.log
                .line(&format!("Warning: failed to record tmux activity for task #{}: {e}", task.id));
        }
    }

    /// Consumes turn-end sentinels; advances the task on one.
    async fn check_sentinels(&mut self, task: &Task) {
        // The sentinels are consumed before the advance, so a failed one is
        // tried again only after a new sentinel.
        match engine::check_paused(&self.ctx, task).await {
            Ok(Tick::Wait) => {}
            Ok(Tick::AtPrompt) => {
                self.mark_at_prompt(task.id);
                self.note_activity(task.id);
            }
            Ok(Tick::Advance) => {
                self.mark_at_prompt(task.id);
                // The next step starts with fresh supervision.
                self.supervised.remove(&task.id);
                let flow = crate::flow::Flow {
                    store: &self.ctx.store,
                    env: &self.ctx.env,
                    scheduler: &self.scheduler,
                    log: &self.log,
                    spawner: &self.ctx.spawner,
                    verify_fix: &self.ctx.verify_fix,
                    live: &self.ctx.live,
                    slots: &self.ctx.slots,
                    checkout_locks: &self.ctx.checkout_locks,
                    config_cache: &self.ctx.config_cache,
                };
                match flow.advance(task.id).await {
                    Ok(outcome) => self.log.line(&format!("Task #{}: auto-advance: {outcome}", task.id)),
                    Err(e) => self.log.line(&format!("Task #{}: auto-advance failed: {e}", task.id)),
                }
            }
            Err(e) => self.log.line(&format!("Task #{}: tmux monitor: {e}", task.id)),
        }
    }

    fn mark_at_prompt(&mut self, task_id: i64) {
        if let Some(tracked) = self.tracked.get_mut(&task_id) {
            tracked.at_prompt = true;
        }
    }

    fn idle_since(&self, task_id: i64) -> Option<Instant> {
        self.tracked.get(&task_id).and_then(|t| t.idle_since)
    }

    /// The idle pass, then the soft cap pass.
    async fn hibernate_passes(&mut self, live: Vec<Task>) {
        let Settings { hibernate_after, max_live_sessions } = self.settings;
        if live.is_empty() || (hibernate_after.is_zero() && max_live_sessions == 0) {
            return;
        }
        let now = Instant::now();
        let mut hibernated = BTreeSet::new();
        if !hibernate_after.is_zero() {
            for task in &live {
                let Some(since) = self.idle_since(task.id) else {
                    continue;
                };
                if now.duration_since(since) < hibernate_after || !self.eligible(task).await {
                    continue;
                }
                if self.hibernate(task.id, "idle").await {
                    hibernated.insert(task.id);
                }
            }
        }
        if max_live_sessions == 0 {
            return;
        }
        let mut live_count = live.len() - hibernated.len();
        if live_count <= max_live_sessions {
            return;
        }
        let mut candidates: Vec<(Instant, &Task)> = live
            .iter()
            .filter(|t| !hibernated.contains(&t.id))
            .filter_map(|t| self.idle_since(t.id).map(|since| (since, t)))
            .filter(|(since, _)| now.duration_since(*since) >= CAP_MIN_IDLE)
            .collect();
        candidates.sort_by_key(|(since, _)| *since);
        for (_, task) in candidates {
            if live_count <= max_live_sessions {
                return;
            }
            if self.eligible(task).await && self.hibernate(task.id, "cap").await {
                live_count -= 1;
            }
        }
    }

    /// Whether the task's session may be killed now.
    async fn eligible(&self, task: &Task) -> bool {
        if task.hibernated_at.is_some() {
            return false;
        }
        let Some(tracked) = self.tracked.get(&task.id) else {
            return false;
        };
        if tracked.activity != Activity::Idle || !tracked.at_prompt {
            return false;
        }
        match tmux_session::resolve_resume(&self.ctx, task).await {
            Ok(target) if target.scoped && target.resumable() => {}
            _ => return false,
        }
        match exec::tmux::attached(&tracked.session).await {
            Ok(attached) => !attached,
            Err(e) => {
                self.log.line(&format!(
                    "Warning: failed to check tmux clients for task #{}, not hibernating: {e}",
                    task.id
                ));
                false
            }
        }
    }

    /// Kills a task's session, leaving the task paused at `tmux`, and marks
    /// it hibernated.
    async fn hibernate(&mut self, task_id: i64, reason: &str) -> bool {
        let task = match self.ctx.store.get_task(task_id).await {
            Ok(task) => task,
            Err(e) => {
                self.log
                    .line(&format!("Warning: failed to reload task #{task_id} for hibernation: {e}"));
                return false;
            }
        };
        if task.status != Status::Tmux || task.hibernated_at.is_some() {
            return false;
        }
        if let Some(session) = tmux_session::live_session(&self.ctx, &task).await
            && let Err(e) = exec::tmux::kill(&session).await
        {
            self.log
                .line(&format!("Warning: failed to kill tmux session for task #{}: {e}", task.id));
            if exec::tmux::exists(&session).await {
                return false;
            }
        }
        if let Ok(target) = tmux_session::resolve_resume(&self.ctx, &task).await
            && !task.worktree_path.is_empty()
        {
            engine::sentinel::clear(std::path::Path::new(&task.worktree_path), &target.label).await;
        }
        if let Err(e) = self.ctx.store.set_hibernated_at(task.id, Some(Timestamp::now())).await {
            self.log
                .line(&format!("Warning: failed to mark task #{} hibernated: {e}", task.id));
            return false;
        }
        self.tracked.remove(&task.id);
        self.log.line(&format!(
            "Hibernated tmux session for task #{} (reason: {reason})",
            task.id
        ));
        true
    }

    /// Restores a `tmux` task's missing session.
    async fn wake(&mut self, task_id: i64) -> Result<String, String> {
        let task = self
            .ctx
            .store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to get task: {e}"))?;
        if task.status != Status::Tmux {
            return Err(format!("task is not in tmux state (status: {})", task.status));
        }
        let restored = tmux_session::restore_session(&self.ctx, &task, false)
            .await
            .map_err(|e| format!("failed to wake tmux session: {e}"))?;
        if task.hibernated_at.is_some()
            && let Err(e) = self.ctx.store.set_hibernated_at(task.id, None).await
        {
            self.log.line(&format!(
                "Warning: failed to clear hibernation marker for task #{}: {e}",
                task.id
            ));
        }
        Ok(match restored {
            Restored::AlreadyLive => format!("task #{} already has a live tmux session", task.id),
            Restored::Resumed => {
                self.log
                    .line(&format!("Woke tmux session for task #{} (resumed previous agent session)", task.id));
                format!("task #{} woken (resumed previous agent session)", task.id)
            }
            Restored::Fresh => {
                self.log.line(&format!(
                    "Woke tmux session for task #{} (no resumable agent session; started fresh)",
                    task.id
                ));
                format!("task #{} woken (started a fresh agent session)", task.id)
            }
        })
    }
}

/// Kills the session of every task of every registered project on
/// shutdown. Only a task's own exact session names are killed, so a
/// session that only shares a project's prefix, or a task's prefix,
/// survives. Failures are logged and never stop the shutdown.
pub(crate) async fn kill_task_sessions(store: &Store, log: &Log) {
    let Ok(projects) = store.list_projects().await else {
        return;
    };
    let Ok(sessions) = exec::tmux::list_sessions().await else {
        return;
    };
    for project in projects {
        let mut owned = Vec::new();
        for session in &sessions {
            let Some(id) = domain::task::tmux_session_task_id(&project.name, session) else {
                continue;
            };
            let Ok(task) = store.get_task(id).await else { continue };
            if task.project_id == project.id
                && domain::task::tmux_session_names(&project.name, id, &task.slug).contains(session)
            {
                owned.push(session);
            }
        }
        for session in owned {
            if let Err(e) = exec::tmux::kill(session).await {
                log.line(&format!("Warning: failed to kill tmux session {session}: {e}"));
            }
        }
    }
}
