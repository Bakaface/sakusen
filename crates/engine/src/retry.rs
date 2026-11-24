//! Requeueing a classified step failure.
//!
//! The run records the failure class; once the run has failed, this decides
//! whether the task goes back to `pending` at the same step or fails.

use crate::failure::{self, Class, Input};
use crate::run::{RunContext, RunEnd, load_config, task_workflow};
use crate::tasklog::TaskLog;
use config::RetryPolicy;
use domain::text::quote;
use domain::instance;
use domain::task::Status;
use jiff::Timestamp;
use std::path::PathBuf;
use store::{RetryCount, Task};

/// The retry policy of the task's current step; the defaults when the project config cannot be
/// loaded.
async fn policy(ctx: &RunContext, task: &Task, root: &std::path::Path) -> RetryPolicy {
    let Ok(cfg) = load_config(&ctx.env, root).await else {
        return RetryPolicy::default();
    };
    let Ok(workflow) = task_workflow(&ctx.store, task, &cfg).await else {
        return RetryPolicy::default();
    };
    let by_name = workflow
        .steps
        .iter()
        .find(|s| !task.current_step.is_empty() && s.name == task.current_step);
    let step = by_name.or_else(|| usize::try_from(task.step_index).ok().and_then(|i| workflow.steps.get(i)));
    match step {
        Some(step) => cfg.step_retry(&workflow, step),
        None => cfg.workflow_retry(&workflow),
    }
}

/// UTC, RFC 3339 to the second.
fn utc_stamp(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Decides what a failed run does to its task: requeued (the run ends as
/// done, everything written) or failed with `message`, which may gain a
/// suffix.
pub(crate) async fn after_failure(ctx: &RunContext, id: i64, mut message: String) -> RunEnd {
    let store = &ctx.store;
    let task = match store.get_task(id).await {
        Ok(task) => task,
        Err(e) => {
            (ctx.log)(&format!("Warning: failed to re-read task #{id} for retry: {e}"));
            return RunEnd::Failed(message);
        }
    };
    if !matches!(task.status, Status::Running | Status::SummarizingStep) {
        return RunEnd::Failed(message);
    }
    let Some(class) = Class::parse(&task.last_failure_class) else {
        return RunEnd::Failed(message);
    };
    let root = match store.get_project(task.project_id).await {
        Ok(project) => PathBuf::from(project.path),
        Err(_) => return RunEnd::Failed(message),
    };
    let tlog = TaskLog {
        path: instance::repo_logs_dir(&root).join(id.to_string()).join("task.log"),
    };
    let log_line = async |text: String| {
        if let Err(e) = tlog.line(&text).await {
            (ctx.log)(&format!("Warning: failed to write task log for task #{id}: {e}"));
        }
    };

    let policy = policy(ctx, &task, &root).await;
    let now = Timestamp::now();
    let f = failure::classify(&Input { log_tail: &message, ..Input::default() }, now);
    let reason = f.reason.clone();
    let step = quote(&task.current_step);
    let attempt = task.step_attempts.saturating_add(1);
    let max = policy.max_attempts;
    let delay = |n: i64| policy.next_delay(u32::try_from(n).unwrap_or(u32::MAX), failure::jitter());

    let (at, count, label, shown) = match class {
        Class::Transient => {
            if message.ends_with(failure::IDLE_REPEATED) {
                log_line(format!("Step {step} failed (transient, attempt {attempt}/{max}): {reason}; giving up")).await;
                return RunEnd::Failed(message);
            }
            if attempt >= max {
                message.push_str(&format!("; giving up after {max} attempts"));
                log_line(format!("Step {step} failed (transient, attempt {attempt}/{max}): {reason}; giving up")).await;
                return RunEnd::Failed(message);
            }
            let at = now.checked_add(delay(attempt)).unwrap_or(now);
            (at, RetryCount::Attempt, "transient failure", format!("{attempt}/{max}"))
        }
        Class::Quota => {
            if policy.quota_wait.is_zero() {
                log_line(format!("Step {step} failed (quota, attempt {attempt}/{max}): {reason}; giving up")).await;
                return RunEnd::Failed(message);
            }
            let at = failure::quota_retry_at(policy.quota_wait, &f, now);
            (at, RetryCount::None, "quota failure", format!("{attempt}/{max}"))
        }
        Class::Timeout => {
            let attempt = task.timeout_attempts.saturating_add(1);
            let of = policy.max_timeouts.saturating_add(1);
            if task.timeout_attempts >= policy.max_timeouts {
                message.push_str("; timed out");
                log_line(format!("Step {step} failed (timeout, attempt {attempt}/{of}): {reason}; giving up")).await;
                return RunEnd::Failed(message);
            }
            let at = now.checked_add(delay(attempt)).unwrap_or(now);
            (at, RetryCount::Timeout, "timeout", format!("{attempt}/{of}"))
        }
        Class::Permanent => {
            log_line(format!("Step {step} failed (permanent, attempt {attempt}/{max}): {reason}; giving up")).await;
            return RunEnd::Failed(message);
        }
    };

    let stamp = utc_stamp(at);
    let retry_message = format!("{label} in step {step} (attempt {shown}): {reason}; retrying at {stamp}");
    match store
        .schedule_retry(id, at, class.as_str().to_owned(), count, retry_message.clone())
        .await
    {
        Ok(true) => {}
        Ok(false) => return RunEnd::Failed(message),
        Err(e) => {
            (ctx.log)(&format!("Warning: failed to schedule retry for task #{id}: {e}"));
            return RunEnd::Failed(message);
        }
    }
    (ctx.log)(&format!("Task #{id}: {retry_message}"));
    log_line(format!(
        "Step {step} failed ({}, attempt {shown}): {reason}; retrying at {stamp}",
        class.as_str()
    ))
    .await;
    RunEnd::Done
}
