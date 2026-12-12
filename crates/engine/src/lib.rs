//! Workflow engine, merge and notifications.
#![forbid(unsafe_code)]

mod capture;
mod checkpoint;
pub mod checkout_locks;
mod commitmsg;
pub mod config_cache;
mod conflicts;
pub mod failure;
mod fanout;
mod finalize;
mod follow_up;
pub use follow_up::planned_follow_up_target;
mod images;
pub mod live;
mod loopexit;
mod messages;
mod notify;
pub use notify::task_failed;
mod parallel;
pub use parallel::{isolated_branch_worktrees, remove_task_isolated_branches};
mod prompt;
mod retry;
mod run;
mod session;
mod setup;
pub mod slots;
pub mod scheduler;
pub mod sentinel;
pub mod summarizer;
mod tasklog;
mod tmux_step;
pub mod tmux_session;
mod verify;
mod verify_report;

pub use finalize::fast_track_task;
pub use prompt::format_track_chain;
pub use fanout::{ChildSpec, Spawner};
pub use run::{RunContext, run_task};
pub use verify_report::{VerifyFixHost, VerifyFixOutcome, VerifyFixRequest};
pub use tmux_step::{Tick, check_paused, record_paused_tmux_step_end};

/// Where the engine writes daemon diagnostics (the daemon log).
pub type DaemonLog = std::sync::Arc<dyn Fn(&str) + Send + Sync>;
