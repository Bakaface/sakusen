//! The scheduler actor: polls for startable tasks, claims them, and runs at most `max_workers` at
//! once, queueing the rest first in, first out. It also stops runs on request and records how each
//! run ended.

use crate::run::{RunContext, RunEnd, run_task};
use jiff::Timestamp;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{Id, JoinSet};
use tokio_util::sync::CancellationToken;

/// Scheduling settings read once at daemon start.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub poll_interval: Duration,
    pub max_workers: usize,
    /// The isolated branch limit: `max_workers`, or `None` when it is zero or below.
    pub branch_limit: Option<usize>,
}

/// What a stopped run's end does to its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopMode {
    /// `stop`: the cancelled run fails the task.
    Fail,
    /// `retry`: the cancelled run reports no outcome.
    Quiet,
}

/// The answer to a stop request.
pub enum Stopping {
    /// The task had no run tracked by this daemon.
    NotRunning,
    /// The task's last run in this daemon has already ended; a stop leaves it alone and succeeds.
    Ended,
    /// The run was cancelled; the receiver fires once its end is recorded.
    Cancelled(oneshot::Receiver<()>),
}

enum Command {
    Stop {
        id: i64,
        mode: StopMode,
        reply: oneshot::Sender<Stopping>,
    },
    Start {
        id: i64,
        claim: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// The cause a manual start reports when the task is already claimed or running.
pub const ALREADY_TRACKED: &str = "task already tracked";

/// Each task waiting for the project root, mapped to the task holding it. The scheduler owns it and
/// publishes each change.
type WorkdirWaits = BTreeMap<i64, i64>;

/// The agent this daemon created for a task: its latest run, queued, running or ended. Entries last
/// until the daemon stops; a new run of the task replaces its entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub task_id: i64,
    /// `pending`, `running`, `completed`, `failed` or `stopped`.
    pub state: &'static str,
    /// When the run began; `None` for an agent that never started.
    pub started_at: Option<Timestamp>,
    /// The failed run's error.
    pub error: String,
}

/// Each task's agent, by task ID.
type Agents = BTreeMap<i64, Agent>;

/// A handle that sends commands to the scheduler. Cheap to clone.
#[derive(Clone)]
pub struct Handle {
    tx: mpsc::Sender<Command>,
    waits: watch::Receiver<WorkdirWaits>,
    agents: watch::Receiver<Agents>,
}

/// The scheduler's command inbox, passed to [`run`].
pub struct Inbox {
    rx: mpsc::Receiver<Command>,
    waits: watch::Sender<WorkdirWaits>,
    agents: watch::Sender<Agents>,
}

/// Creates a scheduler handle and the inbox [`run`] reads.
pub fn channel() -> (Handle, Inbox) {
    let (tx, rx) = mpsc::channel(64);
    let (waits_tx, waits) = watch::channel(WorkdirWaits::new());
    let (agents_tx, agents) = watch::channel(Agents::new());
    (
        Handle { tx, waits, agents },
        Inbox {
            rx,
            waits: waits_tx,
            agents: agents_tx,
        },
    )
}

impl Handle {
    /// The task holding the project root a pending task waits for, or 0 when it is not waiting.
    pub fn workdir_held_by(&self, id: i64) -> i64 {
        self.waits.borrow().get(&id).copied().unwrap_or(0)
    }

    /// Every agent this daemon has created, in task order.
    pub fn agents(&self) -> Vec<Agent> {
        self.agents.borrow().values().cloned().collect()
    }

    /// Cancels the task's run. Fails when the scheduler is gone.
    pub async fn stop(&self, id: i64, mode: StopMode) -> Result<Stopping, String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Stop { id, mode, reply })
            .await
            .map_err(|_| "scheduler is not running".to_owned())?;
        rx.await.map_err(|_| "scheduler is not running".to_owned())
    }

    /// Starts a task's run by hand, skipping dependencies, the earliest start time and the
    /// shared-tree gate. With `claim` the task must still be `pending` and moves to `running`;
    /// otherwise its status is left as it is. The worker cap still holds: a start beyond it is
    /// queued.
    pub async fn start(&self, id: i64, claim: bool) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Start { id, claim, reply })
            .await
            .map_err(|_| "scheduler is not running".to_owned())?;
        rx.await.map_err(|_| "scheduler is not running".to_owned())?
    }
}

/// One run in flight.
struct Live {
    id: i64,
    cancel: CancellationToken,
    stopped: Option<StopMode>,
    waiters: Vec<oneshot::Sender<()>>,
}

struct Scheduler {
    ctx: RunContext,
    settings: Settings,
    cancel: CancellationToken,
    /// The runs in flight, owned here so their end frees a slot without an
    /// upward channel.
    runs: JoinSet<RunEnd>,
    /// The run state of each entry in `runs`.
    live: BTreeMap<Id, Live>,
    /// Claimed tasks waiting for a slot.
    queue: VecDeque<i64>,
    /// Tasks whose last run in this daemon has ended. They stay tracked until the daemon stops, as
    /// an agent in a terminal state does.
    ended: BTreeSet<i64>,
    /// Pending tasks waiting for the project root.
    waits: watch::Sender<WorkdirWaits>,
    /// The agent of each task this daemon has queued or started.
    agents: watch::Sender<Agents>,
    /// Failure notifications being delivered, so a slow delivery command never holds up the loop.
    notices: JoinSet<()>,
}

/// Runs the scheduler until `cancel` fires and every run it started has
/// ended.
pub async fn run(ctx: RunContext, settings: Settings, cancel: CancellationToken, inbox: Inbox) {
    let Inbox {
        rx: mut inbox,
        waits,
        agents,
    } = inbox;
    let mut s = Scheduler {
        ctx,
        settings,
        cancel,
        runs: JoinSet::new(),
        live: BTreeMap::new(),
        queue: VecDeque::new(),
        ended: BTreeSet::new(),
        waits,
        agents,
        notices: JoinSet::new(),
    };
    // The first tick fires at once: one pass runs at startup.
    let mut ticker = tokio::time::interval(settings.poll_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut startup = true;
    loop {
        tokio::select! {
            () = s.cancel.cancelled() => break,
            _ = ticker.tick() => {
                s.pass(startup).await;
                startup = false;
            }
            Some(cmd) = inbox.recv() => s.command(cmd).await,
            Some(joined) = s.runs.join_next_with_id() => {
                let (run, end) = match joined {
                    Ok((run, end)) => (run, end),
                    Err(e) => (e.id(), RunEnd::Interrupted),
                };
                s.finished(run, end).await;
            }
            Some(_) = s.notices.join_next() => {}
        }
    }
    // Shutdown: start nothing more; running tasks see the cancellation and
    // end on their own. The slot is released only once each has ended.
    while let Some(joined) = s.runs.join_next_with_id().await {
        let (run, end) = match joined {
            Ok((run, end)) => (run, end),
            Err(e) => (e.id(), RunEnd::Interrupted),
        };
        s.finished(run, end).await;
    }
    while s.notices.join_next().await.is_some() {}
}

impl Scheduler {
    fn tracked(&self, id: i64) -> bool {
        self.queue.contains(&id) || self.live.values().any(|l| l.id == id)
    }

    /// One poll pass. The startup pass evaluates startable tasks before suspended parents; every
    /// later pass wakes parents first, so a parent whose children finished resumes on that tick.
    async fn pass(&mut self, startup: bool) {
        if startup {
            self.claim_pass().await;
            self.wake_parents().await;
        } else {
            self.wake_parents().await;
            self.claim_pass().await;
        }
    }

    /// Parked fanout parents whose children are due go back to pending and re-enter their step.
    async fn wake_parents(&self) {
        match self.ctx.store.wake_parents().await {
            Ok(woken) => {
                for id in woken {
                    (self.ctx.log)(&format!("Task #{id} woke: its fanout children are ready"));
                }
            }
            Err(e) => (self.ctx.log)(&format!("Failed to wake fanout parents: {e}")),
        }
    }

    /// Claims startable tasks in order and starts or queues them.
    async fn claim_pass(&mut self) {
        let tasks = match self.ctx.store.claimable(Timestamp::now()).await {
            Ok(tasks) => tasks,
            Err(e) => {
                (self.ctx.log)(&format!("Failed to get claimable tasks: {e}"));
                return;
            }
        };
        let claimable: BTreeSet<i64> = tasks.iter().map(|t| t.id).collect();
        for task in tasks {
            if self.cancel.is_cancelled() {
                return;
            }
            if self.tracked(task.id) {
                continue;
            }
            // Evaluated per task against fresh state, so a task started earlier in this pass
            // already holds the root.
            match self.workdir_holder(&task).await {
                Ok(Some(holder)) => {
                    self.note_wait(task.id, holder);
                    continue;
                }
                Ok(None) => self.clear_wait(task.id),
                Err(e) => {
                    (self.ctx.log)(&format!("Failed to check working tree for task #{}: {e}", task.id));
                    continue;
                }
            }
            match self.ctx.store.claim(task.id).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    (self.ctx.log)(&format!("Failed to claim task #{}: {e}", task.id));
                    continue;
                }
            }
            if self.queue.is_empty() && self.can_start().await {
                self.start(task.id).await;
            } else {
                self.enqueue(task.id);
            }
        }
        // A task that left the claimable set waits for nothing.
        self.waits.send_if_modified(|w| {
            let before = w.len();
            w.retain(|id, _| claimable.contains(id));
            w.len() != before
        });
        self.drain_queue().await;
    }

    /// The active task holding the project root when `task` must wait for it: only a no-worktree
    /// task whose workflow sets `exclusive_workdir` waits, and any other active no-worktree task of
    /// its project holds the root. A definition that cannot be read is not opted in.
    async fn workdir_holder(&self, task: &store::Task) -> Result<Option<(i64, String)>, String> {
        if task.worktree {
            return Ok(None);
        }
        let Some(version) = task.workflow_version else {
            return Ok(None);
        };
        let opted_in = match self.ctx.store.workflow_version(version).await {
            Ok(text) => config::Workflow::from_snapshot(&text).is_ok_and(|w| w.exclusive_workdir),
            Err(_) => false,
        };
        if !opted_in {
            return Ok(None);
        }
        let holders = self.ctx.store.root_holders(task.project_id, task.id).await.map_err(|e| e.to_string())?;
        Ok(holders.into_iter().next())
    }

    /// Records that `id` waits on `holder`, logging when the wait starts or the holder changes.
    fn note_wait(&self, id: i64, (holder, status): (i64, String)) {
        let changed = self.waits.send_if_modified(|w| w.insert(id, holder) != Some(holder));
        if changed {
            (self.ctx.log)(&format!("Task #{id}: waiting for working tree, held by task #{holder} ({status})"));
        }
    }

    /// Drops the wait of `id`, logging when it had been waiting.
    fn clear_wait(&self, id: i64) {
        if self.waits.send_if_modified(|w| w.remove(&id).is_some()) {
            (self.ctx.log)(&format!("Task #{id}: working tree free, starting"));
        }
    }

    /// Whether one more task may start; branches waiting for a slot go first.
    async fn can_start(&self) -> bool {
        self.live.len() < self.settings.max_workers && self.ctx.slots.can_start(self.live.len()).await
    }

    /// Starts queued tasks, oldest first, while slots allow.
    async fn drain_queue(&mut self) {
        while !self.queue.is_empty() && !self.cancel.is_cancelled() && self.can_start().await {
            if let Some(next) = self.queue.pop_front() {
                self.start(next).await;
            }
        }
    }

    /// Queues a claimed task for a slot; its agent waits unstarted.
    fn enqueue(&mut self, id: i64) {
        self.queue.push_back(id);
        self.set_agent(id, "pending", None, String::new());
    }

    /// Records the task's agent, replacing an earlier one.
    fn set_agent(&self, task_id: i64, state: &'static str, started_at: Option<Timestamp>, error: String) {
        self.agents.send_modify(|a| {
            a.insert(
                task_id,
                Agent {
                    task_id,
                    state,
                    started_at,
                    error,
                },
            );
        });
    }

    /// Moves the task's agent to an ended state, keeping its start time.
    fn end_agent(&self, task_id: i64, state: &'static str, error: String) {
        self.agents.send_modify(|a| {
            if let Some(agent) = a.get_mut(&task_id) {
                agent.state = state;
                agent.error = error;
            }
        });
    }

    async fn start(&mut self, id: i64) {
        self.set_agent(id, "running", Some(Timestamp::now()), String::new());
        let ctx = self.ctx.clone();
        let cancel = self.cancel.child_token();
        self.ended.remove(&id);
        let handle = self.runs.spawn(run_task(ctx, id, cancel.clone()));
        self.live.insert(
            handle.id(),
            Live {
                id,
                cancel,
                stopped: None,
                waiters: Vec::new(),
            },
        );
        self.ctx.slots.set_active(self.live.len()).await;
    }

    async fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Start { id, claim, reply } => {
                let started = self.start_now(id, claim).await;
                let _ = reply.send(started);
            }
            Command::Stop { id, mode, reply } => {
                let answer = if let Some(pos) = self.queue.iter().position(|q| *q == id) {
                    // Claimed but never started: nothing to cancel.
                    self.queue.remove(pos);
                    self.end_agent(id, "stopped", String::new());
                    let (tx, rx) = oneshot::channel();
                    let _ = tx.send(());
                    Stopping::Cancelled(rx)
                } else if let Some(live) = self.live.values_mut().find(|l| l.id == id) {
                    live.cancel.cancel();
                    // A quiet stop wins over a failing one: a retry must not
                    // see its reset overwritten.
                    if live.stopped != Some(StopMode::Quiet) {
                        live.stopped = Some(mode);
                    }
                    let (tx, rx) = oneshot::channel();
                    live.waiters.push(tx);
                    Stopping::Cancelled(rx)
                } else if self.ended.contains(&id) {
                    Stopping::Ended
                } else {
                    Stopping::NotRunning
                };
                // The requester may have given up; nothing to do then.
                let _ = reply.send(answer);
            }
        }
    }

    async fn start_now(&mut self, id: i64, claim: bool) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            return Err("daemon is shutting down".to_owned());
        }
        if self.tracked(id) {
            return Err(ALREADY_TRACKED.to_owned());
        }
        if claim && !self.ctx.store.claim(id).await.map_err(|e| e.to_string())? {
            return Err(ALREADY_TRACKED.to_owned());
        }
        if self.queue.is_empty() && self.can_start().await {
            self.start(id).await;
        } else {
            self.enqueue(id);
        }
        Ok(())
    }

    /// A run ended: its end is recorded, its slot frees and the oldest
    /// queued task starts.
    async fn finished(&mut self, run: Id, end: RunEnd) {
        if let Some(live) = self.live.remove(&run) {
            self.ended.insert(live.id);
            let (state, error) = match (&live.stopped, &end) {
                (Some(_), _) | (None, RunEnd::Interrupted) => ("stopped", String::new()),
                (None, RunEnd::Done) => ("completed", String::new()),
                (None, RunEnd::Failed(message)) => ("failed", message.clone()),
            };
            self.end_agent(live.id, state, error);
            self.ctx.slots.forget(live.id).await;
            self.ctx.slots.set_active(self.live.len()).await;
            self.record(&live, end).await;
            let (ctx, id) = (self.ctx.clone(), live.id);
            self.notices.spawn(async move { crate::finalize::release_origin_branch(&ctx, id).await });
            for waiter in live.waiters {
                let _ = waiter.send(());
            }
        }
        self.drain_queue().await;
    }

    /// Fails the dependents of a task that failed for good.
    async fn cascade(&self, id: i64) {
        match self.ctx.store.fail_dependents(id).await {
            Ok(failed) => {
                for dep in failed {
                    (self.ctx.log)(&format!("Failed task #{dep}: cascaded from failed task #{id}"));
                }
            }
            Err(e) => (self.ctx.log)(&format!(
                "Warning: failed to cascade failure of task #{id} to its dependents: {e}"
            )),
        }
    }

    /// The error of a stopped run: the cancelled step's, as a step whose agent was cancelled
    /// reports it, else a plain stop.
    async fn stopped_error(&self, id: i64) -> String {
        match self.ctx.store.get_task(id).await {
            Ok(task) if !task.current_step.is_empty() => format!(
                "step {} failed: context canceled",
                domain::text::quote(&task.current_step)
            ),
            _ => crate::run::STOPPED.to_owned(),
        }
    }

    async fn record(&mut self, live: &Live, end: RunEnd) {
        let store = &self.ctx.store;
        let id = live.id;
        let written = match (live.stopped, end) {
            (Some(StopMode::Quiet), _) => return,
            (_, RunEnd::Done) => return,
            // A stopped run fails its task like any agent failure, so its dependents fail with it.
            (Some(StopMode::Fail), RunEnd::Interrupted) => {
                let written = store.fail_task(id, self.stopped_error(id).await).await;
                self.cascade(id).await;
                written
            }
            (stopped, RunEnd::Failed(message)) => {
                let written = store.fail_task(id, message).await;
                self.cascade(id).await;
                // A stopped agent sends no failure.
                if stopped.is_none() && matches!(written, Ok(true)) {
                    let ctx = self.ctx.clone();
                    self.notices.spawn(async move { crate::notify::task_failed(&ctx, id).await });
                }
                written
            }
            (None, RunEnd::Interrupted) => store.resume_reset_task(id).await,
        };
        if let Err(e) = written {
            (self.ctx.log)(&format!("Failed to record the end of task #{id}: {e}"));
        }
    }
}
