//! SQLite storage.
//!
//! One store thread owns the only connection; every read and write is a job
//! sent to it over a bounded channel, answered over a oneshot, so blocking
//! SQLite calls never run on the async runtime.
#![forbid(unsafe_code)]

mod agent_processes;
mod dynamic;
mod fanout;
mod passes;
mod registry;
mod routines;
mod schema;
mod runs;
mod sessions;
mod tasks;
mod tracks;

pub use agent_processes::AgentProcess;
pub use dynamic::{ReplaceGuard, dynamic_name};
pub use passes::{ExitGate, StepPass};
pub use registry::{RemoveProjectError, TaskCounts};
pub use routines::{DeclaredRoutine, Routine, fire_time_text};
pub use runs::{RetryCount, StepRow};
pub use sessions::{DropSessions, HeadlessSession, TmuxChat};
pub use tasks::{FanoutOrigin, NewTask, Project, Task, TaskFilter};
pub use tracks::{CreateTrackError, MAX_TRACK_DEPTH, NewTrack, Track};

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use tokio::sync::{mpsc, oneshot};

/// Jobs a caller may have queued for the store thread.
const JOB_QUEUE: usize = 64;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Why a store call failed. The text is the cause that held messages wrap.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The database could not be opened or its schema applied.
    #[error("{0}")]
    Open(String),
    /// A query failed.
    #[error("{0}")]
    Sql(String),
    /// The row asked for does not exist.
    #[error("sql: no rows in result set")]
    NotFound,
    /// The store thread has stopped.
    #[error("database is closed")]
    Closed,
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> StoreError {
        match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound,
            e => StoreError::Sql(e.to_string()),
        }
    }
}

/// A handle to the store thread. Cheap to clone; the thread ends once every
/// handle is dropped.
#[derive(Clone)]
pub struct Store {
    jobs: mpsc::Sender<Job>,
}

/// The store thread itself, joined last at shutdown.
pub struct StoreThread {
    handle: JoinHandle<()>,
}

impl StoreThread {
    /// Waits for the thread to finish its queued jobs and close the
    /// connection. Every [`Store`] handle must be dropped first.
    pub async fn join(self) {
        let handle = self.handle;
        // A panicked store thread has nothing left to close.
        let _joined = tokio::task::spawn_blocking(move || handle.join()).await;
    }
}

/// Opens (creating if needed) the database at `path` on a new store thread.
pub async fn open(path: &Path) -> Result<(Store, StoreThread), StoreError> {
    let path = path.to_path_buf();
    let (jobs, mut job_rx) = mpsc::channel::<Job>(JOB_QUEUE);
    let (ready, ready_rx) = oneshot::channel();
    let handle = std::thread::Builder::new()
        .name("store".into())
        .spawn(move || {
            let mut conn = match connect(&path) {
                Ok(conn) => {
                    let _sent = ready.send(Ok(()));
                    conn
                }
                Err(e) => {
                    let _sent = ready.send(Err(e));
                    return;
                }
            };
            while let Some(job) = job_rx.blocking_recv() {
                job(&mut conn);
            }
        })
        .map_err(|e| StoreError::Open(e.to_string()))?;
    let thread = StoreThread { handle };
    match ready_rx.await {
        Ok(Ok(())) => Ok((Store { jobs }, thread)),
        Ok(Err(e)) => {
            thread.join().await;
            Err(e)
        }
        Err(_) => {
            thread.join().await;
            Err(StoreError::Closed)
        }
    }
}

/// Creates the parent directory, opens the connection and applies the
/// schema.
fn connect(path: &PathBuf) -> Result<Connection, StoreError> {
    if let Some(dir) = path.parent() {
        create_dir(dir)
            .map_err(|e| StoreError::Open(format!("failed to create database directory: {e}")))?;
    }
    let conn = Connection::open(path).map_err(|e| StoreError::Open(e.to_string()))?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| StoreError::Open(e.to_string()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| StoreError::Open(e.to_string()))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| StoreError::Open(e.to_string()))?;
    schema::apply(&conn)?;
    Ok(conn)
}

/// `mkdir -p` with mode 0755.
fn create_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
}

impl Store {
    /// Runs `f` on the store thread and returns its result.
    async fn call<R, F>(&self, f: F) -> Result<R, StoreError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, StoreError> + Send + 'static,
    {
        let (reply, reply_rx) = oneshot::channel();
        let job: Job = Box::new(move |conn| {
            let _sent = reply.send(f(conn));
        });
        self.jobs.send(job).await.map_err(|_| StoreError::Closed)?;
        reply_rx.await.map_err(|_| StoreError::Closed)?
    }
}
