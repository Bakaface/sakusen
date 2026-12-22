//! `sakusen daemon start`: startup, the accept loop and the shutdown sequence.

use crate::files;
use crate::handlers::Handlers;
use crate::log::Log;
use crate::messages;
use crate::rpc;
use domain::text::os_error;
use domain::instance::{self, Env};
use std::os::unix::process::parent_id;
use std::path::PathBuf;
use tokio::net::UnixListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Why the daemon did not start. The text is held.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("failed to create directories: {0}")]
    Dirs(String),
    #[error("daemon already running (PID {pid}, socket {})", socket.display())]
    AlreadyRunning { pid: String, socket: PathBuf },
    #[error("cannot probe daemon socket {}: {cause}", socket.display())]
    Probe { socket: PathBuf, cause: String },
    #[error("failed to remove stale socket: {0}")]
    RemoveStale(String),
    #[error("failed to open database: {0}")]
    Database(String),
    #[error("failed to write pid file: {0}")]
    PidFile(String),
    #[error("failed to listen on socket: {0}")]
    Listen(String),
    /// The runtime or signal handling could not be set up.
    #[error("failed to start daemon runtime: {0}")]
    Runtime(String),
}

/// Runs the daemon in the foreground until it has shut down.
pub fn start(env: &Env, log: Log) -> Result<(), StartError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| StartError::Runtime(e.to_string()))?;
    runtime.block_on(run(env, log))
}

async fn run(env: &Env, log: Log) -> Result<(), StartError> {
    let socket = instance::socket_path(env);
    let pid_file = instance::pid_path(env);
    // Startup order: directories, guard, database, guard
    // again, PID file, socket.
    files::ensure_dir(&instance::data_dir(env)).await?;
    files::claim_socket(&socket, &pid_file, &log).await?;
    let (store, store_thread) = store::open(&instance::db_path(env))
        .await
        .map_err(|e| StartError::Database(e.to_string()))?;
    let served = serve(env, &socket, &pid_file, store, &log).await;
    // The store closes once every handle is gone, before
    // the PID file and socket go.
    store_thread.join().await;
    served?;
    files::remove_on_shutdown(&[&pid_file, &socket], &log).await;
    log.line(messages::STOPPED);
    Ok(())
}

/// Everything after the database is open, up to the end of the shutdown
/// drain. Consumes the store handle so that it is dropped on every path.
async fn serve(
    env: &Env,
    socket: &std::path::Path,
    pid_file: &std::path::Path,
    store: store::Store,
    log: &Log,
) -> Result<(), StartError> {
    files::claim_socket(socket, pid_file, log).await?;
    files::write_pid(pid_file).await?;
    let listener = UnixListener::bind(socket).map_err(|e| {
        StartError::Listen(format!("listen unix {}: bind: {}", socket.display(), os_error(&e)))
    })?;

    let root = CancellationToken::new();
    let tracker = TaskTracker::new();
    let term = signal(SignalKind::terminate()).map_err(|e| StartError::Runtime(e.to_string()))?;
    let int = signal(SignalKind::interrupt()).map_err(|e| StartError::Runtime(e.to_string()))?;
    tracker.spawn(watch_signals(term, int, root.clone(), log.clone()));

    log.line(&messages::started(socket, std::process::id(), parent_id()));

    // Agents a crashed predecessor left running go first, before any task
    // is reset or resumed.
    crate::reap::reap_orphaned_agents(&store, log).await;
    // Recovery: runs interrupted by a crash or shutdown resume
    // at their step on the first poll pass.
    if let Err(e) = store.resume_reset().await {
        log.line(&format!("Failed to recover in-flight tasks: {e}"));
    }
    let (settings, tmux_settings) = daemon_settings(env).await;
    let engine_log = log.clone();
    let spawner = crate::fanout::spawner(crate::fanout::Host {
        store: store.clone(),
        env: env.clone(),
        log: log.clone(),
        tracker: tracker.clone(),
        cancel: root.clone(),
    });
    let verify_fix = crate::verify_fix::host(crate::fanout::Host {
        store: store.clone(),
        env: env.clone(),
        log: log.clone(),
        tracker: tracker.clone(),
        cancel: root.clone(),
    });
    let (live, live_inbox) = engine::live::live_channel();
    tracker.spawn(engine::live::run(root.child_token(), live_inbox));
    let (config_cache, cache_inbox) = engine::config_cache::channel();
    tracker.spawn(engine::config_cache::run(root.child_token(), cache_inbox));
    let (slots, slots_inbox) = engine::slots::channel(settings.max_workers, settings.branch_limit);
    tracker.spawn(engine::slots::run(root.child_token(), slots_inbox));
    let (checkout_locks, checkout_locks_inbox) = engine::checkout_locks::channel();
    tracker.spawn(engine::checkout_locks::run(root.child_token(), checkout_locks_inbox));
    let run_ctx = engine::RunContext {
        store: store.clone(),
        env: env.clone(),
        log: std::sync::Arc::new(move |line: &str| engine_log.line(line)),
        spawner: spawner.clone(),
        live: live.clone(),
        slots: slots.clone(),
        checkout_locks: checkout_locks.clone(),
        verify_fix: verify_fix.clone(),
        config_cache: config_cache.clone(),
    };
    let (scheduler, inbox) = engine::scheduler::channel();
    let (monitor, monitor_inbox) = crate::tmux_monitor::channel();
    tracker.spawn(crate::tmux_monitor::run(
        run_ctx.clone(),
        scheduler.clone(),
        log.clone(),
        tmux_settings,
        root.child_token(),
        monitor_inbox,
    ));
    tracker.spawn(engine::scheduler::run(run_ctx, settings, root.child_token(), inbox));
    // Recovery: finalization interrupted by a crash or
    // shutdown runs again; a failed restart is only logged.
    match store.finalization_in_flight().await {
        Ok(ids) => {
            for id in ids {
                if let Err(e) = scheduler.start(id, false).await {
                    log.line(&format!("Failed to restart finalization of task #{id}: {e}"));
                }
            }
        }
        Err(e) => log.line(&format!("Failed to recover finalizing tasks: {e}")),
    }

    let teardown_store = store.clone();
    let handlers = Handlers {
        shutdown: root.clone(),
        store,
        env: env.clone(),
        scheduler,
        monitor,
        log: log.clone(),
        tracker: tracker.clone(),
        spawner,
        verify_fix,
        live,
        slots,
        checkout_locks,
        config_cache,
    };
    // Routines: the startup pass runs after recovery, then every tick.
    tracker.spawn(crate::routines::run(handlers.clone(), root.child_token()));
    loop {
        tokio::select! {
            () = root.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    tracker.spawn(rpc::serve(stream, handlers.clone(), root.child_token(), log.clone()));
                }
                Err(e) => log.line(&format!("Accept error: {}", os_error(&e))),
            },
        }
    }

    // Shutdown: stop accepting and drain every task; the caller
    // then closes the store and removes the PID file and socket. The
    // process exits only after this.
    drop(listener);
    drop(handlers);
    tracker.close();
    tracker.wait().await;
    crate::tmux_monitor::kill_task_sessions(&teardown_store, log).await;
    Ok(())
}

/// `poll_interval` and `max_workers` from the configuration the daemon starts
/// with, read once. An unloadable configuration leaves the defaults. The
/// daemon's own settings, from the configuration of its working directory: the
/// scheduler's and the hibernation passes'.
async fn daemon_settings(env: &Env) -> (engine::scheduler::Settings, crate::tmux_monitor::Settings) {
    let env = env.clone();
    let cfg = match std::env::current_dir() {
        Ok(cwd) => tokio::task::spawn_blocking(move || config::load(&env, &cwd))
            .await
            .ok()
            .and_then(Result::ok),
        Err(_) => None,
    }
    .unwrap_or_default();
    let scheduler = engine::scheduler::Settings {
        poll_interval: cfg.poll_interval,
        max_workers: usize::try_from(cfg.max_workers).unwrap_or(1).max(1),
        branch_limit: usize::try_from(cfg.max_workers).ok().filter(|&n| n > 0),
    };
    let tmux = crate::tmux_monitor::Settings {
        hibernate_after: cfg.tmux_hibernate_after,
        max_live_sessions: usize::try_from(cfg.tmux_max_live_sessions).unwrap_or(0),
    };
    (scheduler, tmux)
}

/// The first SIGTERM or SIGINT starts the shutdown. The handlers stay
/// installed, so later signals change nothing.
async fn watch_signals(mut term: Signal, mut int: Signal, root: CancellationToken, log: Log) {
    let name = tokio::select! {
        () = root.cancelled() => return,
        _ = term.recv() => "terminated",
        _ = int.recv() => "interrupt",
    };
    log.line(&messages::received_signal(name, std::process::id(), parent_id()));
    root.cancel();
}
