---
paths:
  - "crates/engine/src/finalize.rs"
  - "crates/engine/src/verify*.rs"
  - "crates/engine/src/conflicts.rs"
  - "crates/engine/src/commitmsg.rs"
  - "crates/exec/src/git.rs"
---

# Merge

- **Never disturb the main checkout.** Finalization never discards changes, stashes, resets or switches branches in the project checkout. Its only write there is `git merge --ff-only` while it is clean and on the target branch; otherwise the task waits in `merge-blocked` with the reason, and fails at once if the target branch is gone. A plain git worktree (not a task's) holding the target is treated like the main checkout. A target checked out nowhere, other than the project's base branch, lands by a compare-and-swap `git update-ref` after an ancestry check, without any checkout.
- **Fast-forward only.** The target only ever fast-forwards to the task branch. Conflicts are resolved in the task worktree by rebasing (with the resolver agent), never in the target.
- **Verify the tip that lands.** The verify command runs in the task worktree on the committed tip before the fast-forward; after a rebase moves the tip, it re-runs, and only the landing tip's outcome counts.
- **Re-check readiness right before the fast-forward**, because the target may have been edited, switched or resumed since the wait. There is no merge actor (`concurrency.md`): that re-check, `--ff-only` or the compare-and-swap ref update, and the rebase retry are what keep two tasks merging into one repo correct.
- **Push after merge** (`git.push_after_merge`): only fast-forward pushes of the target to the same-named branch on `origin`, never forced, never failing the task. Pushed: a merge into the main checkout; a follow-up's merge into its origin's branch when that branch is already on origin (remote-tracking `origin/<branch>` or a same-named `origin` upstream), however it landed. Not pushed: any other merge into a task branch (a parent's, a `--target`, or the branch a follow-up's origin landed on), local-only branches.
- The commit-message command never blocks a commit; on failure the title-derived message is used.
