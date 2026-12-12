//! Merging: rebasing onto the base, fast-forwarding the target and pushing.

use super::{Finalizer, Landing, MAX_REBASE_ROUNDS, MERGE_ATTEMPTS, Readiness};
use crate::verify_report::{Outcome, Report};
use domain::task::Status;
use std::path::Path;
use tokio_util::sync::CancellationToken;

impl Finalizer<'_> {
    /// Commits, verifies, waits for a ready target and fast-forwards it, in the checkout holding
    /// it or, when none does, on its ref. Only the outcome of the tip that lands counts: a
    /// re-verify after a rebase replaces it.
    pub(super) async fn merge(&self, cancel: &CancellationToken) -> Result<Option<Report>, String> {
        let branch = &self.task.branch;
        if branch.is_empty() {
            return Err("cannot merge: task branch name is empty".to_owned());
        }
        self.squash_checkpoints()
            .await
            .map_err(|e| format!("checkpoint squash failed: {e}"))?;
        self.log("Committing changes in worktree before merge...").await;
        let message = self.commit_message(cancel).await;
        exec::git::commit_all(&self.worktree(), &message)
            .await
            .map_err(|e| format!("commit failed: {e}"))?;
        let mut outcome = self.verify(cancel).await?;
        self.log(&format!("Checking target checkout is clean and on {}...", self.target)).await;
        self.wait_ready(cancel)
            .await
            .map_err(|e| format!("waiting for target branch: {e}"))?;
        self.log(&format!("Fast-forwarding {} to branch {branch}...", self.target)).await;
        let mut last = String::new();
        let mut rebased = false;
        let mut rounds = 0;
        let mut attempt = 1;
        let mut ref_logged = false;
        while attempt <= MERGE_ATTEMPTS {
            if attempt > 1 {
                self.log(&format!("Merge attempt {attempt}/{MERGE_ATTEMPTS}...")).await;
            }
            // Re-checked right before the fast-forward: the target may have been edited, switched
            // or resumed since the wait.
            let mut landed_in = None;
            let (ran, result) = match self.target_checkout().await {
                Err(e) => (false, Err(e)),
                Ok(r) if !r.blocker.is_empty() => {
                    self.log(&format!("target not ready: {}", r.blocker)).await;
                    self.wait_ready(cancel)
                        .await
                        .map_err(|e| format!("waiting for target branch: {e}"))?;
                    continue;
                }
                Ok(Readiness { landing: Landing::Checkout(dir), .. }) => {
                    let Some(_held) = self.ctx.checkout_locks.lock(&dir, cancel).await else {
                        return Err("waiting for target branch: context canceled".to_owned());
                    };
                    // Another merge may have landed in or switched the checkout while this one
                    // waited for it.
                    match self.target_checkout().await {
                        Ok(Readiness { landing: Landing::Checkout(now), blocker, .. })
                            if now == dir && blocker.is_empty() => {}
                        _ => continue,
                    }
                    let landed = match exec::git::merge_ff_only(&dir, branch).await {
                        Ok(()) => Ok(exec::git::head(&dir).await),
                        Err(e) => Err(e),
                    };
                    landed_in = Some(dir);
                    (true, landed)
                }
                Ok(Readiness { landing: Landing::Ref, .. }) => {
                    if !ref_logged {
                        ref_logged = true;
                        self.log(&format!(
                            "{} is not checked out anywhere; fast-forwarding its ref without a checkout",
                            self.target
                        ))
                        .await;
                    }
                    (true, self.fast_forward_ref().await.map(Ok))
                }
            };
            let e = match result {
                Ok(landed) => {
                    self.log("Merge successful").await;
                    let merged_commit = landed.clone().unwrap_or_default();
                    self.record_hash(landed, "base commit").await;
                    self.push(landed_in.as_deref()).await;
                    return Ok(self.verify_report(merged_commit, outcome).await);
                }
                Err(e) => e,
            };
            if rebased && ran && self.base_moved_past().await {
                if rounds >= MAX_REBASE_ROUNDS {
                    return Err(format!(
                        "merge failed: base branch kept moving: {} advanced after each of {MAX_REBASE_ROUNDS} successful rebases; last error: {e}",
                        self.target
                    ));
                }
                rounds += 1;
                (self.ctx.log)(&format!(
                    "Task #{}: {} moved during rebase; retrying without consuming an attempt (round {rounds}/{MAX_REBASE_ROUNDS}): {e}",
                    self.task.id, self.target
                ));
                self.log(&format!(
                    "Merge attempt {attempt}/{MERGE_ATTEMPTS} not counted: {} moved during rebase; retrying without consuming an attempt (round {rounds}/{MAX_REBASE_ROUNDS})",
                    self.target
                ))
                .await;
                if let Some(o) = self.refresh_and_reverify(cancel).await? {
                    outcome = Some(o);
                }
                continue;
            }
            self.log(&format!("Merge attempt {attempt}/{MERGE_ATTEMPTS} failed (counted): {e}")).await;
            last = e;
            if attempt == MERGE_ATTEMPTS {
                break;
            }
            if let Some(o) = self.refresh_and_reverify(cancel).await? {
                outcome = Some(o);
            }
            rebased = true;
            attempt += 1;
        }
        Err(format!("merge failed after {MERGE_ATTEMPTS} attempts: {last}"))
    }

    /// Pushes the target branch to `origin` under `git.push_after_merge`, after a merge into the
    /// main checkout or a follow-up's merge into its origin's branch when that branch is already
    /// on origin. Any other merge into a task's branch is not pushed. A rejected (non-fast-forward)
    /// or failed push is logged and never fails the task, since the merge has already landed.
    async fn push(&self, landed_in: Option<&Path>) {
        if !self.git.push_after_merge || !exec::git::has_origin(&self.root).await {
            return;
        }
        let main = landed_in == Some(self.root.as_path());
        if !main && !self.follow_up_into_origin_branch().await {
            return;
        }
        self.log(&format!("Pushing {} to origin...", self.target)).await;
        match exec::git::push_to_origin(&self.root, &self.target).await {
            Ok(()) => self.log("Push successful").await,
            Err(e) => self.log(&format!("Warning: push to origin failed: {e}")).await,
        }
    }

    /// Whether this follow-up merges into its origin task's branch and that branch is on origin.
    async fn follow_up_into_origin_branch(&self) -> bool {
        let Some(id) = self.task.follow_up_of else {
            return false;
        };
        let Ok(origin) = self.ctx.store.get_task(id).await else {
            return false;
        };
        !origin.branch.is_empty()
            && origin.branch == self.target
            && exec::git::on_origin(&self.root, &self.target).await
    }

    /// Moves the target's ref to the task worktree's HEAD when that is a fast-forward and the ref
    /// has not moved since it was read. Returns the landed hash.
    async fn fast_forward_ref(&self) -> Result<String, String> {
        let old = exec::git::branch_head(&self.root, &self.target).await?;
        let new = exec::git::head(&self.worktree()).await?;
        if !exec::git::is_ancestor(&self.root, &old, &new).await? {
            return Err(format!(
                "fast-forward of {} not possible: {} is not an ancestor of {}",
                self.target, self.target, self.task.branch
            ));
        }
        exec::git::update_branch_ref(&self.root, &self.target, &new, &old).await?;
        Ok(new)
    }

    /// Whether the target is no longer an ancestor of the task branch: the base advanced since the
    /// last rebase. A failed check is logged and reads as no, so the failure counts.
    async fn base_moved_past(&self) -> bool {
        match exec::git::is_ancestor(&self.worktree(), &self.target, &self.task.branch).await {
            Ok(ancestor) => !ancestor,
            Err(e) => {
                (self.ctx.log)(&format!("Warning: task #{}: {e}", self.task.id));
                false
            }
        }
    }

    /// Rebases onto the target and verifies the new tip when the rebase moved it; `None` when it
    /// was not re-verified.
    async fn refresh_and_reverify(&self, cancel: &CancellationToken) -> Result<Option<Outcome>, String> {
        let before = exec::git::head(&self.worktree()).await;
        self.refresh_from_base(cancel).await?;
        let after = exec::git::head(&self.worktree()).await;
        if matches!((&before, &after), (Ok(a), Ok(b)) if a == b) {
            return Ok(None);
        }
        self.verify(cancel).await
    }

    /// Rebases the task branch onto the target, running the resolver for each commit that stops on
    /// conflicts. A failure never leaves the worktree mid-rebase.
    async fn refresh_from_base(&self, cancel: &CancellationToken) -> Result<(), String> {
        self.log(&format!("Rebasing branch onto {}...", self.target)).await;
        let result = self.rebase_resolving(cancel).await;
        if result.is_err()
            && let Err(e) = exec::git::abort_rebase(&self.worktree()).await
        {
            (self.ctx.log)(&format!("Warning: task #{}: {e}", self.task.id));
        }
        result
    }

    async fn rebase_resolving(&self, cancel: &CancellationToken) -> Result<(), String> {
        let wt = self.worktree();
        let mut step = exec::git::rebase_into(&wt, &self.target).await;
        while let Err(cause) = step {
            let files = exec::git::conflicted_files(&wt)
                .await
                .map_err(|e| format!("could not list conflicts: {e}"))?;
            if files.is_empty() {
                return Err(format!("rebase failed with no conflicted files: {cause}"));
            }
            (self.ctx.log)(&format!(
                "Task #{} has {} conflicted files during rebase, invoking resolver",
                self.task.id,
                files.len()
            ));
            self.log(&format!("Found {} conflicted files, invoking resolver...", files.len())).await;
            let marked = self.set_status_best_effort(Status::ResolvingConflicts).await;
            let resolver = crate::conflicts::Resolver {
                ctx: self.ctx,
                task: &self.task,
                cfg: self.cfg,
                workflow: self.workflow,
                root: &self.root,
                tlog: self.tlog,
                target: &self.target,
            };
            let resolved = resolver.resolve(&files, cancel).await;
            if marked {
                self.set_status_best_effort(Status::Finalizing).await;
            }
            resolved.map_err(|e| format!("rebase conflict resolution failed: {e}"))?;
            let remaining = exec::git::conflicted_files(&wt)
                .await
                .map_err(|e| format!("failed to verify conflict resolution: {e}"))?;
            if !remaining.is_empty() {
                return Err(format!(
                    "resolver left {} files still conflicted: [{}]",
                    remaining.len(),
                    remaining.join(" ")
                ));
            }
            (self.ctx.log)(&format!("Task #{} conflicts resolved, continuing rebase", self.task.id));
            self.log("Conflicts resolved, continuing rebase...").await;
            step = exec::git::continue_rebase(&wt).await;
        }
        Ok(())
    }
}
