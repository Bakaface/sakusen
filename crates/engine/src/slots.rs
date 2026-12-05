//! Worker slots shared by task runs and isolated parallel branches. A leaf actor: the scheduler
//! asks it before starting a task, and a run's isolated branches ask it before their agent starts,
//! so neither awaits the other.
//!
//! Each task's first held branch slot borrows the task's own slot; each
//! further one counts against the worker limit. Branches waiting for a slot
//! are served before pending tasks.

use std::collections::{BTreeMap, VecDeque};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

enum Msg {
    /// The scheduler's count of running tasks changed.
    Active(usize),
    /// Whether one more task may start beside `active` running ones.
    CanStart { active: usize, reply: oneshot::Sender<bool> },
    Acquire { task_id: i64, reply: oneshot::Sender<()> },
    Release(i64),
    /// The task's run ended: whatever it still holds is freed.
    Forget(i64),
    Usage { reply: oneshot::Sender<Usage> },
}

/// Worker slots in use, counted as the start gate counts them, and the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub in_use: usize,
    pub max: usize,
}

/// A handle to the slot actor. Cheap to clone.
#[derive(Clone)]
pub struct Slots {
    tx: mpsc::Sender<Msg>,
}

/// The actor's receiving end and limits, consumed by [`run`].
pub struct SlotsInbox {
    rx: mpsc::Receiver<Msg>,
    task_limit: usize,
    branch_limit: Option<usize>,
}

/// Creates the slot actor's handle and inbox. `task_limit` is the
/// scheduler's worker cap; `branch_limit` is `None` when `max_workers` is
/// zero or below, which leaves branches unlimited.
pub fn channel(task_limit: usize, branch_limit: Option<usize>) -> (Slots, SlotsInbox) {
    let (tx, rx) = mpsc::channel(256);
    (
        Slots { tx },
        SlotsInbox {
            rx,
            task_limit,
            branch_limit,
        },
    )
}

impl Slots {
    /// Reports the number of running tasks.
    pub(crate) async fn set_active(&self, active: usize) {
        // A stopped actor means shutdown.
        drop(self.tx.send(Msg::Active(active)).await);
    }

    /// Whether a queued task may start now; false while branches wait.
    pub(crate) async fn can_start(&self, active: usize) -> bool {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Msg::CanStart { active, reply }).await.is_err() {
            return false;
        }
        rx.await.unwrap_or(false)
    }

    /// Waits for a branch slot of the task. `Err` when `cancel` fires
    /// first or the actor is gone.
    pub(crate) async fn acquire(&self, task_id: i64, cancel: &CancellationToken) -> Result<(), ()> {
        let (reply, rx) = oneshot::channel();
        tokio::select! {
            () = cancel.cancelled() => return Err(()),
            sent = self.tx.send(Msg::Acquire { task_id, reply }) => sent.map_err(|_| ())?,
        }
        tokio::select! {
            () = cancel.cancelled() => {
                // A grant that raced the cancellation is handed back.
                self.release(task_id).await;
                Err(())
            }
            got = rx => got.map_err(|_| ()),
        }
    }

    /// Frees one branch slot of the task.
    pub(crate) async fn release(&self, task_id: i64) {
        drop(self.tx.send(Msg::Release(task_id)).await);
    }

    /// Frees every branch slot the task still holds.
    pub(crate) async fn forget(&self, task_id: i64) {
        drop(self.tx.send(Msg::Forget(task_id)).await);
    }

    /// The worker slots in use and the worker limit.
    pub async fn usage(&self) -> Result<Usage, String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Msg::Usage { reply })
            .await
            .map_err(|_| "scheduler is not running".to_owned())?;
        rx.await.map_err(|_| "scheduler is not running".to_owned())
    }
}

struct State {
    task_limit: usize,
    branch_limit: Option<usize>,
    active: usize,
    held: BTreeMap<i64, usize>,
    waiters: VecDeque<(i64, oneshot::Sender<()>)>,
}

impl State {
    /// Branch slots held beyond the one each task borrows from itself.
    fn extra(&self) -> usize {
        self.held.values().map(|h| h.saturating_sub(1)).sum()
    }

    /// Workers counted against the task limit: running tasks, plus extra
    /// branches when branches are limited.
    fn in_use(&self) -> usize {
        let extra = if self.branch_limit.is_some() { self.extra() } else { 0 };
        self.active.saturating_add(extra)
    }

    /// Whether one more worker fits beside the running tasks and extra
    /// branches.
    fn room(&self) -> bool {
        match self.branch_limit {
            None => true,
            Some(limit) => self.active.saturating_add(self.extra()) < limit,
        }
    }

    fn grantable(&self, task_id: i64) -> bool {
        self.held.get(&task_id).copied().unwrap_or(0) == 0 || self.room()
    }

    fn grant(&mut self, task_id: i64, reply: oneshot::Sender<()>) {
        // A waiter that gave up takes nothing.
        if reply.send(()).is_ok() {
            let held = self.held.entry(task_id).or_insert(0);
            *held = held.saturating_add(1);
        }
    }

    /// Serves waiting branches in order while they fit.
    fn serve(&mut self) {
        while let Some((task_id, _)) = self.waiters.front() {
            if !self.grantable(*task_id) {
                return;
            }
            if let Some((task_id, reply)) = self.waiters.pop_front() {
                self.grant(task_id, reply);
            }
        }
    }

    fn release(&mut self, task_id: i64, all: bool) {
        if let Some(held) = self.held.get_mut(&task_id) {
            *held = if all { 0 } else { held.saturating_sub(1) };
            if *held == 0 {
                self.held.remove(&task_id);
            }
        }
        self.waiters.retain(|(id, reply)| !(all && *id == task_id) && !reply.is_closed());
        self.serve();
    }
}

/// Runs the slot actor until `cancel` fires or every handle is gone.
pub async fn run(cancel: CancellationToken, inbox: SlotsInbox) {
    let SlotsInbox {
        mut rx,
        task_limit,
        branch_limit,
    } = inbox;
    let mut s = State {
        task_limit,
        branch_limit,
        active: 0,
        held: BTreeMap::new(),
        waiters: VecDeque::new(),
    };
    loop {
        let msg = tokio::select! {
            () = cancel.cancelled() => return,
            msg = rx.recv() => match msg {
                Some(msg) => msg,
                None => return,
            },
        };
        match msg {
            Msg::Active(active) => {
                s.active = active;
                s.serve();
            }
            Msg::CanStart { active, reply } => {
                s.active = active;
                s.waiters.retain(|(_, r)| !r.is_closed());
                let ok = s.waiters.is_empty() && s.in_use() < s.task_limit;
                // The scheduler may have gone; nothing to do then.
                let _ = reply.send(ok);
            }
            Msg::Acquire { task_id, reply } => {
                s.waiters.retain(|(_, r)| !r.is_closed());
                if s.held.get(&task_id).copied().unwrap_or(0) == 0 || (s.waiters.is_empty() && s.room()) {
                    s.grant(task_id, reply);
                } else {
                    s.waiters.push_back((task_id, reply));
                }
            }
            Msg::Release(task_id) => s.release(task_id, false),
            Msg::Forget(task_id) => s.release(task_id, true),
            Msg::Usage { reply } => {
                // The asker may have gone; nothing to do then.
                let _ = reply.send(Usage {
                    in_use: s.in_use(),
                    max: s.task_limit,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use std::collections::{BTreeMap, VecDeque};

    fn state(limit: Option<usize>, active: usize) -> State {
        State {
            task_limit: limit.unwrap_or(1),
            branch_limit: limit,
            active,
            held: BTreeMap::new(),
            waiters: VecDeque::new(),
        }
    }

    #[test]
    fn first_branch_borrows_the_task_slot() {
        let mut s = state(Some(1), 1);
        assert!(s.grantable(7));
        s.held.insert(7, 1);
        assert!(!s.grantable(7));
        assert!(state(None, 5).room());
    }

    #[test]
    fn extra_counts_beyond_the_first() {
        let mut s = state(Some(3), 2);
        s.held.insert(1, 2);
        s.held.insert(2, 1);
        assert_eq!(s.extra(), 1);
        assert!(!s.room());
    }

    #[test]
    fn in_use_counts_extra_branches_only_when_limited() {
        let mut s = state(Some(3), 2);
        s.held.insert(1, 2);
        s.held.insert(2, 1);
        assert_eq!(s.in_use(), 3);
        s.branch_limit = None;
        assert_eq!(s.in_use(), 2);
    }

    #[tokio::test]
    async fn usage_reports_slots_in_use_and_the_limit() {
        use super::{Usage, channel, run};
        use tokio_util::sync::CancellationToken;

        let cancel = CancellationToken::new();
        let (slots, inbox) = channel(3, Some(3));
        let actor = tokio::spawn(run(cancel.clone(), inbox));

        assert_eq!(slots.usage().await, Ok(Usage { in_use: 0, max: 3 }));
        slots.set_active(2).await;
        assert_eq!(slots.usage().await, Ok(Usage { in_use: 2, max: 3 }));

        slots.set_active(1).await;
        let never = CancellationToken::new();
        assert_eq!(slots.acquire(7, &never).await, Ok(()));
        assert_eq!(slots.acquire(7, &never).await, Ok(()));
        assert_eq!(slots.usage().await, Ok(Usage { in_use: 2, max: 3 }));
        assert!(slots.can_start(1).await);
        assert_eq!(slots.acquire(7, &never).await, Ok(()));
        assert_eq!(slots.usage().await, Ok(Usage { in_use: 3, max: 3 }));
        assert!(!slots.can_start(1).await, "extra branches fill the limit");
        slots.forget(7).await;
        assert_eq!(slots.usage().await, Ok(Usage { in_use: 1, max: 3 }));
        assert!(slots.can_start(1).await);

        cancel.cancel();
        actor.await.unwrap();
        assert_eq!(slots.usage().await, Err("scheduler is not running".to_owned()));
    }
}
