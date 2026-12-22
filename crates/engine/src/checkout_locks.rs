//! One lock per checkout that merges land in, owned by a leaf actor. Two `git merge --ff-only`
//! runs in one checkout race: the loser rewrites the index and files, then fails to move HEAD,
//! leaving the checkout dirty. Landings in a checkout therefore take its lock.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

struct Get {
    dir: PathBuf,
    reply: oneshot::Sender<Arc<Semaphore>>,
}

/// A handle to the checkout lock actor. Cheap to clone.
#[derive(Clone)]
pub struct CheckoutLocks {
    tx: mpsc::Sender<Get>,
}

/// The actor's receiving end, consumed by [`run`].
pub struct CheckoutLocksInbox {
    rx: mpsc::Receiver<Get>,
}

/// Creates the actor's handle and inbox.
pub fn channel() -> (CheckoutLocks, CheckoutLocksInbox) {
    let (tx, rx) = mpsc::channel(256);
    (CheckoutLocks { tx }, CheckoutLocksInbox { rx })
}

/// A held checkout lock; dropping it releases the checkout.
pub(crate) struct Held(#[expect(dead_code, reason = "held for its drop")] OwnedSemaphorePermit);

impl CheckoutLocks {
    /// Waits for the lock of the checkout at `dir`. `None` when `cancel` fires first or the actor
    /// is gone.
    pub(crate) async fn lock(&self, dir: &Path, cancel: &CancellationToken) -> Option<Held> {
        // One checkout may be reached by differently spelled paths (symlinks, git's own form).
        let dir = tokio::fs::canonicalize(dir).await.unwrap_or_else(|_| dir.to_path_buf());
        let (reply, rx) = oneshot::channel();
        let sem = tokio::select! {
            () = cancel.cancelled() => return None,
            got = async {
                self.tx.send(Get { dir, reply }).await.ok()?;
                rx.await.ok()
            } => got?,
        };
        tokio::select! {
            () = cancel.cancelled() => None,
            permit = sem.acquire_owned() => permit.ok().map(Held),
        }
    }
}

/// Runs the actor until `cancel` fires or every handle is gone.
pub async fn run(cancel: CancellationToken, mut inbox: CheckoutLocksInbox) {
    let mut locks: BTreeMap<PathBuf, Arc<Semaphore>> = BTreeMap::new();
    loop {
        let Get { dir, reply } = tokio::select! {
            () = cancel.cancelled() => return,
            msg = inbox.rx.recv() => match msg {
                Some(msg) => msg,
                None => return,
            },
        };
        // A lock only the map still references is neither held nor awaited.
        locks.retain(|_, sem| Arc::strong_count(sem) > 1);
        let sem = locks.entry(dir).or_insert_with(|| Arc::new(Semaphore::new(1)));
        // The caller may have given up waiting.
        drop(reply.send(Arc::clone(sem)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn one_landing_per_checkout_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let cancel = CancellationToken::new();
        let (locks, inbox) = channel();
        let actor = tokio::spawn(run(cancel.clone(), inbox));
        let never = CancellationToken::new();
        let short = Duration::from_millis(50);

        let held = locks.lock(&a, &never).await.unwrap();
        let other = tokio::time::timeout(short, locks.lock(&b, &never)).await;
        assert!(other.unwrap().is_some(), "another checkout is not blocked");
        let respelled = tmp.path().join("b/../a");
        let waiter = {
            let locks = locks.clone();
            tokio::spawn(async move { locks.lock(&respelled, &CancellationToken::new()).await.is_some() })
        };
        tokio::time::sleep(short).await;
        assert!(!waiter.is_finished(), "the same checkout waits, however its path is spelled");
        drop(held);
        assert!(tokio::time::timeout(Duration::from_secs(5), waiter).await.unwrap().unwrap());

        let held = locks.lock(&a, &never).await.unwrap();
        let gave_up = CancellationToken::new();
        gave_up.cancel();
        assert!(locks.lock(&a, &gave_up).await.is_none(), "a cancelled wait takes nothing");
        drop(held);
        assert!(tokio::time::timeout(short, locks.lock(&a, &never)).await.unwrap().is_some());

        cancel.cancel();
        actor.await.unwrap();
    }
}
