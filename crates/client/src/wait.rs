//! Waiting for tasks to reach a status.

use crate::{Client, RequestError};
use domain::text::quote;
use domain::task::Status;
use proto::{Reply, Request, TaskInfo};
use std::time::Duration;
use tokio::time::Instant;

/// How often every watched task is re-read.
///
/// The daemon offers no change feed yet, so this re-read is the only way a
/// waiter learns of a change; a notification path joins it once
/// subscriptions exist.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// The statuses a wait targets by default.
pub const DEFAULT_STATUSES: [Status; 4] = [
    Status::Completed,
    Status::Failed,
    Status::MergeFailed,
    Status::MergeBlocked,
];

/// Trims and de-duplicates status names; none gives the defaults.
pub fn parse_statuses(names: &[String]) -> Result<Vec<Status>, String> {
    if names.is_empty() {
        return Ok(DEFAULT_STATUSES.to_vec());
    }
    let mut out = Vec::new();
    for name in names {
        let Some(status) = Status::parse(name.trim()) else {
            let valid: Vec<&str> = Status::ALL.iter().map(|s| s.as_str()).collect();
            return Err(format!("unknown status {} (valid: {})", quote(name), valid.join(", ")));
        };
        if !out.contains(&status) {
            out.push(status);
        }
    }
    Ok(out)
}

/// The end of a wait, printed as `wait`'s JSON result.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WaitResult {
    /// Tasks in a target status at the deciding check; empty on timeout.
    pub matched: Vec<TaskInfo>,
    /// The latest snapshot of every watched task, in input order.
    pub tasks: Vec<TaskInfo>,
    pub timed_out: bool,
}

/// Why a wait failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WaitError {
    #[error("get task #{0}: {1}")]
    Get(i64, RequestError),
    #[error("get task #{0}: unexpected reply")]
    Reply(i64),
}

/// Blocks until any of `ids` is in one of `statuses`, or until `timeout`
/// (none waits indefinitely). Repeated IDs count once.
pub async fn wait_for_status(
    client: &Client,
    ids: &[i64],
    statuses: &[Status],
    timeout: Option<Duration>,
) -> Result<WaitResult, WaitError> {
    let mut unique: Vec<i64> = Vec::new();
    for id in ids {
        if !unique.contains(id) {
            unique.push(*id);
        }
    }
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let mut tasks = Vec::with_capacity(unique.len());
        for &id in &unique {
            match client.request(Request::GetTask { task_id: id }).await {
                Ok(Reply::Task { task }) => tasks.push(*task),
                Ok(_) => return Err(WaitError::Reply(id)),
                Err(e) => return Err(WaitError::Get(id, e)),
            }
        }
        let matched: Vec<TaskInfo> = tasks
            .iter()
            .filter(|t| Status::parse(&t.status).is_some_and(|s| statuses.contains(&s)))
            .cloned()
            .collect();
        if !matched.is_empty() {
            return Ok(WaitResult {
                matched,
                tasks,
                timed_out: false,
            });
        }
        let next = Instant::now() + POLL_INTERVAL;
        match deadline {
            Some(d) if d <= next => {
                tokio::time::sleep_until(d).await;
                return Ok(WaitResult {
                    matched: Vec::new(),
                    tasks,
                    timed_out: true,
                });
            }
            _ => tokio::time::sleep_until(next).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(parse_statuses(&[]).unwrap(), DEFAULT_STATUSES.to_vec());
        let names = [" pending ".to_owned(), "pending".to_owned(), "failed".to_owned()];
        assert_eq!(parse_statuses(&names).unwrap(), vec![Status::Pending, Status::Failed]);
        let err = parse_statuses(&["bogus".to_owned()]).unwrap_err();
        assert!(err.starts_with("unknown status \"bogus\" (valid: pending, init, running,"), "{err}");
        assert!(err.ends_with("completed, failed, merge-failed)"), "{err}");
    }
}
