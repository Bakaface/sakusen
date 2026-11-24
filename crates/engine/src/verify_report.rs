//! The verify note of a merged tip that failed verify or passed only after failing, and the fix
//! task a failure spawns under `git.verify_on_failure: fix_task`. The engine never creates tasks
//! itself: fix tasks go through the daemon's [`VerifyFixHost`].

use crate::run::RunContext;
use crate::tasklog::TaskLog;
use domain::text::quote;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use store::Task;

/// The verify outcome of one tip.
#[derive(Debug, Clone, Default)]
pub(crate) struct Outcome {
    pub(crate) command: String,
    /// Failed or timed out on every attempt.
    pub(crate) failed: bool,
    pub(crate) reason: String,
    /// Verify runs on the tip.
    pub(crate) attempts: u32,
    /// Salient lines of the last failed run.
    pub(crate) salient: String,
    /// `verify.log` of the last failed run; empty when not written.
    pub(crate) log_path: String,
}

/// The verify outcome of a fast-forwarded tip worth reporting.
#[derive(Debug, Clone)]
pub(crate) struct Report {
    pub(crate) outcome: Outcome,
    /// The target checkout's HEAD after the fast-forward; empty when
    /// unknown.
    pub(crate) merged_commit: String,
    pub(crate) base_branch: String,
    /// The target is another task's branch.
    pub(crate) parent_merge: bool,
}

/// What the engine asks the daemon for: a new fix task, or the failure
/// recorded on the project's open one.
#[derive(Debug, Clone)]
pub struct VerifyFixRequest {
    pub merged_id: i64,
    pub project_id: i64,
    pub title: String,
    pub input: String,
    /// Empty runs the project's default workflow.
    pub workflow: String,
    pub priority: String,
    /// The merged task's target branch; empty is the project base.
    pub target_branch: String,
    /// Appended to an already-open fix task's input.
    pub addendum: String,
    /// When non-empty, nothing is appended to an open fix task whose input
    /// already contains it.
    pub dedupe_key: String,
}

/// What the host did: the fix task's ID (0 when there is none), whether it
/// was created, and the error, if any.
#[derive(Debug, Clone, Default)]
pub struct VerifyFixOutcome {
    pub id: i64,
    pub created: bool,
    pub error: Option<String>,
}

/// Creates or reuses a project's open verify fix task.
pub type VerifyFixHost = Arc<dyn Fn(VerifyFixRequest) -> Pin<Box<dyn Future<Output = VerifyFixOutcome> + Send>> + Send + Sync>;

/// Whether a verify failure lets the merge proceed.
pub(crate) fn non_blocking(mode: &str) -> bool {
    matches!(mode, "ignore" | "fix_task")
}

/// The mode as the note names it; unset is `block`.
fn mode_name(mode: &str) -> &str {
    if mode.is_empty() { "block" } else { mode }
}

fn attempts_note(attempts: u32) -> String {
    if attempts > 1 { format!(" after {attempts} attempts") } else { String::new() }
}

/// The first 12 hex digits of a commit, or `(unknown)`.
fn short_hash(hash: &str) -> String {
    if hash.is_empty() {
        return "(unknown)".to_owned();
    }
    hash.chars().take(12).collect()
}

/// The note for a failed or flaky merged tip.
fn note(r: &Report, mode: &str) -> String {
    let o = &r.outcome;
    let mut text = if o.failed {
        format!(
            "Verify note: `{}` {}{} on merged commit {}; merged anyway (git.verify_on_failure: {}).",
            o.command,
            o.reason,
            attempts_note(o.attempts),
            short_hash(&r.merged_commit),
            mode_name(mode)
        )
    } else {
        format!(
            "Verify note: `{}` passed on attempt {} after failing (flaky) on merged commit {}.",
            o.command,
            o.attempts,
            short_hash(&r.merged_commit)
        )
    };
    if !o.log_path.is_empty() {
        text.push_str(&format!("\nFull output: {}", o.log_path));
    }
    if o.failed && !o.salient.is_empty() {
        text.push_str(&format!("\nFailures:\n{}", o.salient));
    }
    text
}

/// The input of a new fix task.
fn fix_input(t: &Task, r: &Report) -> String {
    let o = &r.outcome;
    let log_path = if o.log_path.is_empty() { "(not recorded)" } else { o.log_path.as_str() };
    let salient = if o.salient.is_empty() {
        "(no failure lines recognised; read the full output)"
    } else {
        o.salient.as_str()
    };
    let hash = short_hash(&r.merged_commit);
    let base = &r.base_branch;
    format!(
        "The pre-merge verify command failed on {base} after task #{id} {title} was merged anyway (commit {hash}; git.verify_on_failure: fix_task).\n\n\
         Verify command: {command}\n\
         Result: {reason}{attempts}\n\
         Full output: {log_path}\n\
         Merged task: #{id} {plain}, commit {hash}\n\
         Reproduces on {base} before this merge: unknown (not checked)\n\n\
         Failures:\n{salient}\n\n\
         Fix the tests or the code so that `{command}` passes on {base}. If a test is flaky, make it deterministic rather than deleting or skipping it.",
        id = t.id,
        title = quote(&t.title),
        plain = t.title,
        command = o.command,
        reason = o.reason,
        attempts = attempts_note(o.attempts),
    )
}

/// What identifies a failure already recorded in the open fix task: its
/// salient lines, else its result line.
fn dedupe_key(r: &Report) -> String {
    if r.outcome.salient.is_empty() {
        format!("Result: {}", r.outcome.reason)
    } else {
        r.outcome.salient.clone()
    }
}

/// The text appended to an already-open fix task's input.
fn addendum(t: &Task, r: &Report) -> String {
    let o = &r.outcome;
    let mut text = format!(
        "\n\nAnother verify failure, after task #{} {} merged (commit {}):\nResult: {}{}",
        t.id,
        quote(&t.title),
        short_hash(&r.merged_commit),
        o.reason,
        attempts_note(o.attempts)
    );
    if !o.log_path.is_empty() {
        text.push_str(&format!("\nFull output: {}", o.log_path));
    }
    if !o.salient.is_empty() {
        text.push_str(&format!("\nFailures:\n{}", o.salient));
    }
    text
}

/// Asks the host for a fix task and returns the note's `Fix task:` line.
async fn ensure_fix_task(ctx: &RunContext, git: &config::GitSettings, t: &Task, r: &Report) -> String {
    if t.verify_fix_for != 0 {
        return format!(
            "Fix task: not spawned — this task is itself a verify fix task (for #{}).",
            t.verify_fix_for
        );
    }
    if r.parent_merge {
        return format!(
            "Fix task: not spawned — merged into parent task branch {}; the parent's own merge is verified.",
            r.base_branch
        );
    }
    let priority = if git.verify_fix_priority.is_empty() { "high" } else { git.verify_fix_priority.as_str() };
    let req = VerifyFixRequest {
        merged_id: t.id,
        project_id: t.project_id,
        title: format!("Fix failing verify after #{}", t.id),
        input: fix_input(t, r),
        workflow: git.verify_fix_workflow.clone(),
        priority: priority.to_owned(),
        target_branch: t.target_branch.clone(),
        addendum: addendum(t, r),
        dedupe_key: dedupe_key(r),
    };
    let out = (ctx.verify_fix)(req).await;
    match (out.error, out.created, out.id) {
        (Some(e), true, id) => format!("Fix task: #{id} created with an error: {e}."),
        (Some(e), false, id) if id != 0 => {
            format!("Fix task: #{id} already open; recording the failure in its input failed: {e}.")
        }
        (Some(e), _, _) => format!("Fix task: could not be created: {e}."),
        (None, true, id) => format!("Fix task: #{id} created."),
        (None, false, id) => format!("Fix task: #{id} already open; failure recorded in its input."),
    }
}

/// Records the note of a failed or flaky merged tip on the task and, for
/// a failure under `fix_task`, creates or reuses the fix task. Returns the
/// note. A note that cannot be stored is only logged.
pub(crate) async fn record(ctx: &RunContext, git: &config::GitSettings, t: &Task, r: &Report, tlog: &TaskLog) -> String {
    let mut text = note(r, &git.verify_on_failure);
    if r.outcome.failed && git.verify_on_failure == "fix_task" {
        text.push('\n');
        text.push_str(&ensure_fix_task(ctx, git, t, r).await);
    }
    if let Err(e) = ctx.store.set_verify_note(t.id, text.clone()).await {
        (ctx.log)(&format!("Warning: task #{}: failed to record verify note: {e}", t.id));
    }
    let first = text.lines().next().unwrap_or_default();
    let mut lines = vec![format!("Recorded verify note: {first}")];
    if let Some(i) = text.find("\nFix task: ") {
        lines.push(text.get(i + 1..).unwrap_or_default().to_owned());
    }
    for line in lines {
        if let Err(e) = tlog.line(&line).await {
            (ctx.log)(&format!("Warning: failed to write task log for task #{}: {e}", t.id));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(failed: bool, attempts: u32, salient: &str) -> Report {
        Report {
            outcome: Outcome {
                command: "go test ./...".to_owned(),
                failed,
                reason: "exited with code 1".to_owned(),
                attempts,
                salient: salient.to_owned(),
                log_path: "/r/verify.log".to_owned(),
            },
            merged_commit: "0123456789abcdef".to_owned(),
            base_branch: "main".to_owned(),
            parent_merge: false,
        }
    }

    #[test]
    fn failed_and_flaky_notes() {
        assert_eq!(
            note(&report(true, 2, "--- FAIL: TestX"), "ignore"),
            "Verify note: `go test ./...` exited with code 1 after 2 attempts on merged commit 0123456789ab; merged anyway (git.verify_on_failure: ignore).\nFull output: /r/verify.log\nFailures:\n--- FAIL: TestX"
        );
        assert_eq!(
            note(&report(false, 2, "--- FAIL: TestX"), ""),
            "Verify note: `go test ./...` passed on attempt 2 after failing (flaky) on merged commit 0123456789ab.\nFull output: /r/verify.log"
        );
    }

    #[test]
    fn dedupe_falls_back_to_result() {
        assert_eq!(dedupe_key(&report(true, 1, "")), "Result: exited with code 1");
        assert_eq!(dedupe_key(&report(true, 1, "x")), "x");
        assert_eq!(short_hash(""), "(unknown)");
    }
}
