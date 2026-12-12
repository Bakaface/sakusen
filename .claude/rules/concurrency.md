---
paths:
  - "crates/**"
---

# Concurrency

## Ownership

Give each piece of mutable state exactly one owner, and have every other component ask the owner through a message, because shared mutable state creates several sources of truth that race each other.

| Component | Runs as | Owns |
|---|---|---|
| scheduler actor (`engine::scheduler`) | tokio task | claiming startable tasks, the run of each live task (a `run_task` future in its `JoinSet`, with its `CancellationToken`), stop requests, how each run ended |
| slots actor (`engine::slots`) | tokio task | worker slots for task runs and isolated parallel branches |
| live output actor (`engine::live`) | tokio task | the bounded line buffer of each running task |
| checkout lock actor (`engine::checkout_locks`) | tokio task | one lock per checkout that merges land in; a merge holds it from its readiness re-check through `git merge --ff-only` |
| config cache actor (`engine::config_cache`) | tokio task | the last successful configuration load per project root and load mode, with the inputs it read; callers check freshness and load in `spawn_blocking` |
| tmux monitor (`daemon::tmux_monitor`) | tokio task | live tmux session state, pane polling, the hibernation passes |
| verify fix host (`daemon::verify_fix`) | tokio task | creating or reusing verify fix tasks, one request at a time |
| store thread (`store`) | `std::thread` | the only SQLite connection: every read and write |
| rpc (`daemon::rpc`) | tokio tasks | per connection, one reader and one writer draining a bounded outbound queue |
| client connection actor (`client::transport`) | tokio task | the write half and the table of pending requests, paired by ID |
| TUI render loop | synchronous thread | screen state, outside the async boundary |

A run's steps and its finalization execute inside its `run_task` future. There is no per-task command actor and no per-repo merge actor: two tasks fast-forwarding one repository are kept correct by `--ff-only` or the compare-and-swap ref update, the readiness re-check and the rebase retry (`engine::finalize`), and two landing in one checkout also take its checkout lock, because concurrent `git merge --ff-only` runs in one checkout leave the loser's index and files behind. Concurrent `git worktree add` calls on one repo are not serialized either.

## Communication

- Send commands over bounded `tokio::sync::mpsc` and replies over `tokio::sync::oneshot`, so backpressure stays explicit. Every channel in `crates/` is bounded; never add an unbounded channel (`disallowed_methods` bans `unbounded_channel`).
- Make an actor await replies only from actors it does not serve, so the await graph stays acyclic and cannot deadlock. A leaf actor such as slots awaits no one.
- Release a worker slot only after the process has exited, so the worker cap holds.
- Reply to a stop as soon as the run is cancelled, and let the run record its end afterwards, because that is a held contract.
- Commit to the store before acknowledging a side effect, so a crash after an acknowledgement cannot lose the effect.
- Shut down in this order: cancel the root token so nothing new is admitted or accepted, drain every tracked task, then close the store.
- After a reconnect, resend only the requests `Request::is_idempotent` lists, and never a mutation, because nothing de-duplicates a resent mutation.
- The daemon sends no events: there is no change feed and no subscription. Clients poll (`wait` every 5 s, the TUI list every second).

## Blocking

- Never make a blocking call on a runtime thread.
- Run git, tmux and other helpers through `tokio::process::Command` with a timeout, so a hung binary cannot stall an actor.
- Run blocking file I/O and config loading through `tokio::fs` or `spawn_blocking`.
- Run SQLite only on the store thread, reads included. Never open a second connection.

## Cancellation

- Use one `CancellationToken` tree from the daemon's root token. Create a child token from its parent, never standalone.
- Track every `tokio::spawn` through a `TaskTracker` or `JoinSet` owned by the spawner, because shutdown must drain every task.
- Make every `select!` branch cancel-safe; otherwise pin the future outside the loop.
- Stop an agent or helper with TERM to its process group, a 5 s wait (`exec::process::STOP_GRACE`), then KILL to the group. Never rely on `kill_on_drop` to stop one, because it kills only the leader and gives no grace period.

## Timers

See `time.md` for the clock rules and the sleep guard.

## Forbidden patterns

| Pattern | Reason | Enforced by |
|---|---|---|
| `Arc<Mutex<HashMap<…>>>` or any other mutable state shared between actors | several sources of truth | `disallowed_types` |
| a lock guard or `RefCell` borrow held across `.await` | deadlock and stalls | `await_holding_lock`, `await_holding_refcell_ref`, `await_holding_invalid_type` |
| `std::thread::sleep`, blocking `std::process::Command` or `block_in_place` in async code | blocks a runtime thread | `disallowed_methods`, `disallowed_types` |
| an unbounded channel | hides backpressure | `disallowed_methods` |
| `let _ = fut;` or an unused future | the work silently never runs | `let_underscore_future`, `unused_must_use` |
| a detached, untracked spawn | cannot be drained at shutdown | review |
| `HashMap` or `HashSet` | random iteration order leaks into output and tests | `disallowed_types` |
