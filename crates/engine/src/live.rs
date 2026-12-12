//! The live output of running tasks: one bounded line buffer per task with a run in progress, owned
//! by one actor. A run's buffer starts empty and is dropped when the run ends, so a finished task's
//! output is read from its log instead.
//!
//! Each live buffer also samples its activity: the lines entering the task's live stream per
//! [`SAMPLE_EVERY`], which are the headless agent's non-blank stdout lines plus the engine's step
//! header. It is the cheapest honest signal, already counted in memory with no file I/O. Steps
//! without a live stream (tmux steps, which pause the run) have no buffer and so report no data,
//! never a fake value.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

/// Lines kept per task.
const CAPACITY: usize = 10_000;

/// The activity sampling interval.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);

/// Activity samples kept per task.
const SAMPLES: usize = 16;

enum Msg {
    Begin(i64),
    Append(i64, Vec<String>),
    End(i64),
    Get {
        task_id: i64,
        from_line: usize,
        reply: oneshot::Sender<Option<(Vec<String>, usize)>>,
    },
    Activity {
        reply: oneshot::Sender<BTreeMap<i64, Vec<u32>>>,
    },
}

/// A handle to the live output actor.
#[derive(Clone)]
pub struct Live {
    tx: mpsc::Sender<Msg>,
}

/// The actor's receiving end, consumed by [`run`].
pub struct LiveInbox {
    rx: mpsc::Receiver<Msg>,
}

/// Creates the actor's handle and inbox.
pub fn live_channel() -> (Live, LiveInbox) {
    let (tx, rx) = mpsc::channel(256);
    (Live { tx }, LiveInbox { rx })
}

impl Live {
    /// Starts an empty buffer for the task's run.
    pub(crate) async fn begin(&self, task_id: i64) {
        // A stopped actor means shutdown; live output is best-effort.
        drop(self.tx.send(Msg::Begin(task_id)).await);
    }

    /// Appends lines to the task's buffer, if its run is live.
    pub(crate) async fn append(&self, task_id: i64, lines: Vec<String>) {
        drop(self.tx.send(Msg::Append(task_id, lines)).await);
    }

    /// Drops the task's buffer at the end of its run.
    pub(crate) async fn end(&self, task_id: i64) {
        drop(self.tx.send(Msg::End(task_id)).await);
    }

    /// The task's live lines from `from_line` on and the total ever
    /// appended, or `None` when no run of the task is live.
    pub async fn get(&self, task_id: i64, from_line: usize) -> Option<(Vec<String>, usize)> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Msg::Get {
                task_id,
                from_line,
                reply,
            })
            .await
            .ok()?;
        rx.await.ok().flatten()
    }

    /// The activity samples of every task with a live run, oldest first; empty once the actor is
    /// gone.
    pub async fn activity(&self) -> BTreeMap<i64, Vec<u32>> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Msg::Activity { reply }).await.is_err() {
            return BTreeMap::new();
        }
        rx.await.unwrap_or_default()
    }
}

/// One task's ring of the last [`CAPACITY`] lines.
#[derive(Default)]
struct Ring {
    lines: VecDeque<String>,
    total: usize,
    last_total: usize,
    samples: VecDeque<u32>,
}

impl Ring {
    fn append(&mut self, lines: Vec<String>) {
        for line in lines {
            if self.lines.len() == CAPACITY {
                self.lines.pop_front();
            }
            self.lines.push_back(line);
            self.total = self.total.saturating_add(1);
        }
    }

    /// Records the lines appended since the last sample, keeping the newest [`SAMPLES`].
    fn sample(&mut self) {
        let delta = self.total.saturating_sub(self.last_total);
        self.samples.push_back(u32::try_from(delta).unwrap_or(u32::MAX));
        if self.samples.len() > SAMPLES {
            self.samples.pop_front();
        }
        self.last_total = self.total;
    }

    /// Lines from `from_line` on, clamped to the oldest one kept.
    fn get_from(&self, from_line: usize) -> (Vec<String>, usize) {
        if from_line >= self.total {
            return (Vec::new(), self.total);
        }
        let oldest = self.total.saturating_sub(self.lines.len());
        let skip = from_line.saturating_sub(oldest);
        (self.lines.iter().skip(skip).cloned().collect(), self.total)
    }
}

/// Runs the actor until `cancel` fires or every handle is gone.
pub async fn run(cancel: CancellationToken, mut inbox: LiveInbox) {
    let mut buffers: BTreeMap<i64, Ring> = BTreeMap::new();
    let mut ticker = tokio::time::interval_at(Instant::now() + SAMPLE_EVERY, SAMPLE_EVERY);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let msg = tokio::select! {
            () = cancel.cancelled() => return,
            _ = ticker.tick() => {
                for ring in buffers.values_mut() {
                    ring.sample();
                }
                continue;
            }
            msg = inbox.rx.recv() => match msg {
                Some(msg) => msg,
                None => return,
            },
        };
        handle(&mut buffers, msg);
    }
}

fn handle(buffers: &mut BTreeMap<i64, Ring>, msg: Msg) {
    match msg {
        Msg::Begin(id) => {
            buffers.insert(id, Ring::default());
        }
        Msg::Append(id, lines) => {
            if let Some(ring) = buffers.get_mut(&id) {
                ring.append(lines);
            }
        }
        Msg::End(id) => {
            buffers.remove(&id);
        }
        Msg::Get {
            task_id,
            from_line,
            reply,
        } => {
            // The asker may have gone; nothing to do then.
            drop(reply.send(buffers.get(&task_id).map(|r| r.get_from(from_line))));
        }
        Msg::Activity { reply } => {
            let all = buffers.iter().map(|(&id, r)| (id, r.samples.iter().copied().collect())).collect();
            drop(reply.send(all));
        }
    }
}

/// Inserts `[tag] ` after a leading `[HH:MM:SS] ` stamp, or at line start when there is none, so
/// concurrent branches stay attributable in the shared live stream.
pub(crate) fn tag_line(line: &str, tag: &str) -> String {
    if line.starts_with('[')
        && let Some(end) = line.find("] ").filter(|&e| e > 0)
    {
        let (stamp, rest) = line.split_at(end.saturating_add(2));
        return format!("{stamp}[{tag}] {rest}");
    }
    format!("[{tag}] {line}")
}

#[cfg(test)]
mod tests {
    use super::{Ring, SAMPLE_EVERY, SAMPLES, live_channel, run, tag_line};
    use std::collections::BTreeMap;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn tags_after_stamp_or_at_start() {
        assert_eq!(tag_line("[12:00:00] hello", "a"), "[12:00:00] [a] hello");
        assert_eq!(tag_line("hello", "a"), "[a] hello");
        assert_eq!(tag_line("", "a"), "[a] ");
        assert_eq!(tag_line("[x", "a"), "[a] [x");
    }

    #[test]
    fn ring_keeps_total_and_clamps() {
        let mut r = Ring::default();
        r.append(vec!["a".into(), "b".into(), "c".into()]);
        assert_eq!(r.get_from(0), (vec!["a".to_owned(), "b".to_owned(), "c".to_owned()], 3));
        assert_eq!(r.get_from(2), (vec!["c".to_owned()], 3));
        assert_eq!(r.get_from(3), (Vec::<String>::new(), 3));
    }

    #[test]
    fn sample_records_deltas() {
        let mut r = Ring::default();
        r.append(vec!["a".into(), "b".into(), "c".into()]);
        r.sample();
        assert_eq!(Vec::from(r.samples.clone()), vec![3]);
        r.sample();
        assert_eq!(Vec::from(r.samples.clone()), vec![3, 0]);
        r.append(vec!["d".into()]);
        r.sample();
        assert_eq!(Vec::from(r.samples.clone()), vec![3, 0, 1]);
    }

    #[test]
    fn sample_keeps_the_newest_window() {
        let mut r = Ring::default();
        for n in 0..=SAMPLES {
            r.append(vec!["x".to_owned(); n]);
            r.sample();
        }
        assert_eq!(r.samples.len(), SAMPLES);
        assert_eq!(r.samples.front(), Some(&1));
        assert_eq!(r.samples.back(), Some(&u32::try_from(SAMPLES).unwrap()));
    }

    #[test]
    fn sample_saturates() {
        let mut r = Ring { total: usize::try_from(u64::from(u32::MAX) + 5).unwrap(), ..Ring::default() };
        r.sample();
        assert_eq!(Vec::from(r.samples.clone()), vec![u32::MAX]);
    }

    #[tokio::test]
    async fn activity_lists_live_runs_and_end_evicts() {
        let (live, inbox) = live_channel();
        let cancel = CancellationToken::new();
        let actor = tokio::spawn(run(cancel.clone(), inbox));
        assert_eq!(live.activity().await, BTreeMap::new());
        live.begin(7).await;
        live.append(7, vec!["a".into()]).await;
        assert_eq!(live.activity().await, BTreeMap::from([(7, Vec::new())]));
        live.end(7).await;
        assert_eq!(live.activity().await, BTreeMap::new());
        cancel.cancel();
        actor.await.unwrap();
        assert_eq!(live.activity().await, BTreeMap::new());
    }

    #[tokio::test(start_paused = true)]
    async fn every_live_run_is_sampled_each_interval() {
        let (live, inbox) = live_channel();
        let cancel = CancellationToken::new();
        let actor = tokio::spawn(run(cancel.clone(), inbox));
        live.begin(1).await;
        live.begin(2).await;
        live.append(1, vec!["a".into(), "b".into(), "c".into()]).await;
        // Just past each tick, so the actor samples before the test asks.
        tokio::time::sleep(SAMPLE_EVERY + Duration::from_millis(1)).await;
        assert_eq!(live.activity().await, BTreeMap::from([(1, vec![3]), (2, vec![0])]));
        tokio::time::sleep(SAMPLE_EVERY).await;
        assert_eq!(live.activity().await, BTreeMap::from([(1, vec![3, 0]), (2, vec![0, 0])]));
        cancel.cancel();
        actor.await.unwrap();
    }
}
