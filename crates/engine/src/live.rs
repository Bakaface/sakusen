//! The live output of running tasks: one bounded line buffer per task with a run in progress, owned
//! by one actor. A run's buffer starts empty and is dropped when the run ends, so a finished task's
//! output is read from its log instead.

use std::collections::{BTreeMap, VecDeque};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Lines kept per task.
const CAPACITY: usize = 10_000;

enum Msg {
    Begin(i64),
    Append(i64, Vec<String>),
    End(i64),
    Get {
        task_id: i64,
        from_line: usize,
        reply: oneshot::Sender<Option<(Vec<String>, usize)>>,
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
}

/// One task's ring of the last [`CAPACITY`] lines.
#[derive(Default)]
struct Ring {
    lines: VecDeque<String>,
    total: usize,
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
    loop {
        let msg = tokio::select! {
            () = cancel.cancelled() => return,
            msg = inbox.rx.recv() => match msg {
                Some(msg) => msg,
                None => return,
            },
        };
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
    use super::{Ring, tag_line};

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
}
