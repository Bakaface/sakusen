//! The last successful configuration load per project root and load mode,
//! owned by one leaf actor. The actor only stores and returns snapshots;
//! callers check freshness and load in their own `spawn_blocking`, so loads
//! stay concurrent and the actor never blocks.

use config::{Cache, Config, LoadError, Mode, Snapshot};
use domain::instance::Env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

enum Msg {
    Get {
        root: PathBuf,
        mode: Mode,
        reply: oneshot::Sender<Option<Arc<Snapshot>>>,
    },
    Put(PathBuf, Mode, Arc<Snapshot>),
    Remove(PathBuf, Mode),
}

/// A handle to the config cache actor.
#[derive(Clone)]
pub struct ConfigCache {
    tx: mpsc::Sender<Msg>,
}

/// The actor's receiving end, consumed by [`run`].
pub struct ConfigCacheInbox {
    rx: mpsc::Receiver<Msg>,
}

/// Creates the actor's handle and inbox.
pub fn channel() -> (ConfigCache, ConfigCacheInbox) {
    let (tx, rx) = mpsc::channel(256);
    (ConfigCache { tx }, ConfigCacheInbox { rx })
}

enum Outcome {
    Hit(Arc<Snapshot>),
    Miss(Arc<Snapshot>),
    Failed(LoadError),
}

impl ConfigCache {
    async fn get(&self, root: &Path, mode: Mode) -> Option<Arc<Snapshot>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Msg::Get {
                root: root.to_path_buf(),
                mode,
                reply,
            })
            .await
            .ok()?;
        rx.await.ok().flatten()
    }

    /// Loads the configuration for `root` like [`config::load`] or
    /// [`config::load_for_run`], reusing the cached result while nothing it
    /// read has changed. The outer error is a failed blocking task's text.
    pub async fn load(&self, env: &Env, root: &Path, mode: Mode) -> Result<Result<Arc<Config>, LoadError>, String> {
        let prev = self.get(root, mode).await;
        let env = env.clone();
        let dir = root.to_path_buf();
        let outcome = tokio::task::spawn_blocking(move || {
            if let Some(prev) = prev
                && prev.is_fresh(&env)
            {
                return Outcome::Hit(prev);
            }
            match config::load_tracked(&env, &dir, mode) {
                Ok(snap) => Outcome::Miss(Arc::new(snap)),
                Err(e) => Outcome::Failed(e),
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        // A stopped actor means shutdown; caching is best-effort.
        Ok(match outcome {
            Outcome::Hit(snap) => Ok(Arc::clone(snap.config())),
            Outcome::Miss(snap) => {
                let cfg = Arc::clone(snap.config());
                drop(self.tx.send(Msg::Put(root.to_path_buf(), mode, snap)).await);
                Ok(cfg)
            }
            Outcome::Failed(e) => {
                drop(self.tx.send(Msg::Remove(root.to_path_buf(), mode)).await);
                Err(e)
            }
        })
    }
}

/// Runs the actor until `cancel` fires or every handle is gone.
pub async fn run(cancel: CancellationToken, mut inbox: ConfigCacheInbox) {
    let mut cache = Cache::default();
    loop {
        let msg = tokio::select! {
            () = cancel.cancelled() => return,
            msg = inbox.rx.recv() => match msg {
                Some(msg) => msg,
                None => return,
            },
        };
        match msg {
            Msg::Get { root, mode, reply } => {
                // The caller may have given up waiting.
                drop(reply.send(cache.get(&root, mode)));
            }
            Msg::Put(root, mode, snap) => cache.put(root, mode, snap),
            Msg::Remove(root, mode) => cache.remove(&root, mode),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reuses_until_edited_and_never_serves_a_stale_success() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let env = Env::from_vars(Some(home.into_os_string()), None, tmp.path().to_path_buf());
        let file = project.join(".sakusen.yml");
        std::fs::write(&file, "git:\n  base_branch: main\n").unwrap();

        let cancel = CancellationToken::new();
        let (cache, inbox) = channel();
        let actor = tokio::spawn(run(cancel.clone(), inbox));

        let first = cache.load(&env, &project, Mode::Load).await.unwrap().unwrap();
        let second = cache.load(&env, &project, Mode::Load).await.unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &second));

        std::fs::write(&file, "git:\n  base_branch: develop\n").unwrap();
        let edited = cache.load(&env, &project, Mode::Load).await.unwrap().unwrap();
        assert_eq!(edited.base_branch, "develop");

        std::fs::write(&file, "git:\n  base_branch: [\n").unwrap();
        assert!(cache.load(&env, &project, Mode::Load).await.unwrap().is_err());

        cancel.cancel();
        actor.await.unwrap();
    }
}
