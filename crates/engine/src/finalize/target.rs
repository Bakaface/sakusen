//! The target checkout rules and the `merge-blocked` wait.

use super::{BLOCKED_RECHECK, Finalizer, Landing, MAX_BLOCKING_PATHS_SHOWN, Readiness, accepts_merges, base_branch, in_task_worktrees, target_worktree};
use domain::task::Status;
use tokio_util::sync::CancellationToken;

impl Finalizer<'_> {
    /// Where the merge lands and why it cannot land yet, the first match winning: the main
    /// checkout when it is on the target branch; an idle task worktree with that branch checked
    /// out (a child landing on its parent's branch); any other git worktree holding it, unless it
    /// sits among the task worktrees; for the base branch or a missing one, nothing (the main
    /// checkout must switch); otherwise the branch's ref, which no checkout holds.
    pub(super) async fn target_checkout(&self) -> Result<Readiness, String> {
        let branch = exec::git::current_branch(&self.root)
            .await
            .map_err(|e| format!("failed to check target branch: {e}"))?;
        let mut dir = self.root.clone();
        let mut what = "target checkout".to_owned();
        if branch != self.target {
            let blocked = |blocker: String| Readiness { landing: Landing::Ref, blocker, paths: Vec::new() };
            match target_worktree(&self.ctx.store, &self.task, &self.target).await {
                Some(wt) if !accepts_merges(wt.status) => {
                    return Ok(blocked(format!(
                        "{} is checked out in the worktree of task #{}, which is {}",
                        self.target, wt.task_id, wt.status
                    )));
                }
                Some(wt) => {
                    what = format!("target worktree of task #{}", wt.task_id);
                    dir = wt.path;
                }
                None => {
                    let holder = exec::git::worktree_with_branch(&self.root, &self.target)
                        .await
                        .map_err(|e| format!("failed to check target branch: {e}"))?;
                    match holder {
                        // A task worktree the task lookup missed (an isolated parallel branch,
                        // another project's task) may have an agent writing in it.
                        Some(path) if in_task_worktrees(&self.root, &path) => {
                            return Ok(blocked(format!(
                                "{} is checked out in task worktree {}",
                                self.target,
                                path.display()
                            )));
                        }
                        Some(path) => {
                            what = format!("worktree {}", path.display());
                            dir = path;
                        }
                        None if self.target == base_branch(self.cfg)
                            || !exec::git::branch_exists(&self.root, &self.target).await =>
                        {
                            return Ok(blocked(if branch == "HEAD" {
                                format!("main checkout is on a detached HEAD instead of {}", self.target)
                            } else {
                                format!("main checkout is on branch {branch} instead of {}", self.target)
                            }));
                        }
                        None => {
                            return Ok(Readiness { landing: Landing::Ref, blocker: String::new(), paths: Vec::new() });
                        }
                    }
                }
            }
        }
        let paths = exec::git::changed_paths(&dir, &self.cfg.merge_ignore_paths)
            .await
            .map_err(|e| format!("failed to check target branch: {e}"))?;
        let blocker = if paths.is_empty() { String::new() } else { blocked_detail(&what, &paths) };
        Ok(Readiness { landing: Landing::Checkout(dir), blocker, paths })
    }

    /// Waits until the target checkout is ready, sitting in `merge-blocked` with the reason as the
    /// error message meanwhile, then restores the status it had.
    pub(super) async fn wait_ready(&self, cancel: &CancellationToken) -> Result<(), String> {
        let first = self.target_checkout().await?;
        if first.blocker.is_empty() {
            return Ok(());
        }
        self.ensure_target_exists().await?;
        let store = &self.ctx.store;
        let id = self.task.id;
        let prev = store.get_task(id).await.map(|t| t.status).unwrap_or(Status::Finalizing);
        let blocked_at = tokio::time::Instant::now();
        let mut blocker = first.blocker;
        (self.ctx.log)(&format!("Task #{id}: {blocker}, entering merge-blocked state"));
        self.log(&format!("Merge blocked: {blocker}")).await;
        self.write_status_detail(Status::MergeBlocked, blocker.clone()).await;
        crate::notify::merge_blocked(self.cfg, &self.ctx.log, &self.project, &self.task, &blocker, &first.paths)
            .await;
        let timeout = self.cfg.merge_clean_target_timeout;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err("context canceled".to_owned()),
                () = tokio::time::sleep(BLOCKED_RECHECK) => {}
            }
            let latest = match self.target_checkout().await {
                Ok(r) => r.blocker,
                Err(e) => {
                    (self.ctx.log)(&format!("Task #{id}: {e}"));
                    continue;
                }
            };
            if latest.is_empty() {
                (self.ctx.log)(&format!(
                    "Task #{id}: target checkout is clean and on {}, proceeding with merge",
                    self.target
                ));
                self.write_status_detail(prev, String::new()).await;
                return Ok(());
            }
            self.ensure_target_exists().await?;
            if !timeout.is_zero() && blocked_at.elapsed() >= timeout {
                return Err(format!(
                    "target checkout still dirty after {}: {latest}",
                    domain::duration::format(timeout)
                ));
            }
            if latest != blocker {
                blocker = latest;
                self.log(&format!("Merge blocked: {blocker}")).await;
                self.write_status_detail(Status::MergeBlocked, blocker.clone()).await;
            }
        }
    }

    /// Fails a blocked merge at once when its target branch is gone: no wait can bring it back.
    async fn ensure_target_exists(&self) -> Result<(), String> {
        if exec::git::branch_exists(&self.root, &self.target).await {
            Ok(())
        } else {
            Err(format!("target branch {} does not exist", self.target))
        }
    }
}

/// `<checkout> has uncommitted changes: <entries>`, naming at most [`MAX_BLOCKING_PATHS_SHOWN`]
/// entries.
fn blocked_detail(checkout: &str, paths: &[String]) -> String {
    let shown = paths.iter().take(MAX_BLOCKING_PATHS_SHOWN).cloned().collect::<Vec<_>>().join(", ");
    let more = paths.len().saturating_sub(MAX_BLOCKING_PATHS_SHOWN);
    if more == 0 {
        format!("{checkout} has uncommitted changes: {shown}")
    } else {
        format!("{checkout} has uncommitted changes: {shown}, and {more} more")
    }
}
