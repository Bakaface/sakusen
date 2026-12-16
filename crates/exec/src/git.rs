//! Git worktree operations and the change check behind the no-output rule.

use crate::process::{self, Output};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one git call may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a read-only git query that a client waits on may take.
const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// How long one diff-view query may take.
const DIFF_QUERY_TIMEOUT: Duration = Duration::from_secs(15);

/// Output with trailing whitespace removed; leading space is kept because
/// `status --porcelain` lines start with a status column.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

async fn git(dir: &Path, args: &[&str]) -> Result<Output, String> {
    git_with(dir, args, GIT_TIMEOUT).await
}

async fn git_with(dir: &Path, args: &[&str], timeout: Duration) -> Result<Output, String> {
    let dir = dir.to_string_lossy();
    let mut full = vec!["-C", dir.as_ref()];
    full.extend_from_slice(args);
    process::run("git", &full, timeout).await.map_err(|e| e.to_string())
}

/// Runs git and fails with `<cause> (stderr: <stderr>)` on a non-zero exit.
async fn git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_ok_with(dir, args, GIT_TIMEOUT).await
}

async fn git_ok_with(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let out = git_with(dir, args, timeout).await?;
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        Err(format!("{} (stderr: {})", out.status, text(&out.stderr)))
    }
}

/// The diff view's git argv: paths print unquoted, and stat-only changes are
/// left unrefreshed, so with [`DIFF_ENV`] the index is never written.
fn diff_argv<'a>(dir: &'a str, args: &[&'a str]) -> Vec<&'a str> {
    let mut full = vec!["-C", dir, "-c", "core.quotePath=false", "-c", "diff.autoRefreshIndex=false"];
    full.extend_from_slice(args);
    full
}

/// Git takes no optional lock.
const DIFF_ENV: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0")];

/// Runs a read-only git query for the diff view and returns its output
/// whatever the exit status.
pub async fn diff_query(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let dir = dir.to_string_lossy();
    process::run_with_env("git", &diff_argv(&dir, args), None, DIFF_ENV, DIFF_QUERY_TIMEOUT)
        .await
        .map_err(|e| e.to_string())
}

/// [`diff_query`] reading at most `limit` bytes of stdout; `true` when the
/// output was cut there and git stopped.
pub async fn diff_query_bounded(dir: &Path, args: &[&str], limit: usize) -> Result<(Output, bool), String> {
    let dir = dir.to_string_lossy();
    process::run_bounded_with_env("git", &diff_argv(&dir, args), DIFF_ENV, DIFF_QUERY_TIMEOUT, limit)
        .await
        .map_err(|e| e.to_string())
}

/// Force-removes a worktree, tolerating a path git does not know, then
/// deletes any directory left behind and prunes registrations.
pub async fn remove_worktree(repo: &Path, path: &Path) -> Result<(), String> {
    let p = path.to_string_lossy();
    let out = git(repo, &["worktree", "remove", "--force", p.as_ref()]).await?;
    if !out.status.success() {
        let stderr = text(&out.stderr);
        let not_worktree = stderr.contains("is not a working tree") || stderr.contains("not a working tree");
        if !not_worktree && path.exists() {
            return Err(format!(
                "failed to remove worktree: {} (stderr: {stderr})",
                out.status
            ));
        }
    }
    if path.exists() {
        tokio::fs::remove_dir_all(path)
            .await
            .map_err(|e| format!("failed to remove worktree directory: {e}"))?;
    }
    git_ok(repo, &["worktree", "prune"])
        .await
        .map_err(|e| format!("failed to prune worktrees: {e}"))?;
    Ok(())
}

/// Creates a task worktree on a new branch from `base`; when the branch
/// already exists, the worktree is added on it as it is. `base` is resolved
/// to an unambiguous start point first, and the new worktree is verified to
/// be on `branch`.
pub async fn create_worktree(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<(), String> {
    if path.exists() {
        remove_worktree(repo, path)
            .await
            .map_err(|e| format!("failed to remove existing worktree: {e}"))?;
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("failed to create worktree directory: {e}"))?;
    }
    let p = path.to_string_lossy();
    if !branch_exists(repo, branch).await {
        let start = resolve_base(repo, base)
            .await
            .map_err(|e| format!("failed to create worktree: {e}"))?;
        let out = git(repo, &["worktree", "add", "--no-track", "-b", branch, p.as_ref(), start.as_str()]).await?;
        if out.status.success() {
            return verify_on_branch(repo, path, branch).await;
        }
        let stderr = text(&out.stderr);
        if !stderr.contains("already exists") {
            return Err(format!("failed to create worktree: {} (stderr: {stderr})", out.status));
        }
    }
    git_ok(repo, &["worktree", "add", p.as_ref(), branch])
        .await
        .map_err(|e| format!("git: worktree or branch already exists: failed to create worktree: {e}"))?;
    verify_on_branch(repo, path, branch).await
}

/// Ensures a worktree at `path` on `branch`: an existing checkout there is
/// reused untouched; otherwise the worktree is added on the branch when it
/// exists, or on a new branch from `base`, and verified to be on `branch`.
/// Returns whether it was created.
pub async fn ensure_worktree_at(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<bool, String> {
    if is_worktree_root(path).await {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("failed to create worktree directory: {e}"))?;
    }
    let p = path.to_string_lossy();
    let start;
    let args: Vec<&str> = if branch_exists(repo, branch).await {
        // A worktree deleted from disk stays registered until pruned.
        git_ok(repo, &["worktree", "prune"])
            .await
            .map_err(|e| format!("failed to prune worktrees: {e}"))?;
        vec!["worktree", "add", p.as_ref(), branch]
    } else {
        start = resolve_base(repo, base)
            .await
            .map_err(|e| format!("failed to create worktree: {e}"))?;
        vec!["worktree", "add", "--no-track", "-b", branch, p.as_ref(), start.as_str()]
    };
    let out = git(repo, &args).await?;
    if !out.status.success() {
        return Err(format!("failed to create worktree: {} (stderr: {})", out.status, text(&out.stderr)));
    }
    verify_on_branch(repo, path, branch).await?;
    Ok(true)
}

/// The start point to branch from for `base`: the local branch, else the
/// `origin` remote-tracking ref, else any commit-ish `base` names, else the
/// `origin` ref after fetching it. A bare name that resolves to nothing is
/// never returned, because `worktree add` would then check out a branch
/// guessed from a remote-tracking ref instead of creating the new one.
async fn resolve_base(repo: &Path, base: &str) -> Result<String, String> {
    if branch_exists(repo, base).await {
        return Ok(format!("refs/heads/{base}"));
    }
    let tracking = format!("refs/remotes/origin/{base}");
    if ref_exists(repo, &tracking).await {
        return Ok(tracking);
    }
    if ref_exists(repo, &format!("{base}^{{commit}}")).await {
        return Ok(base.to_owned());
    }
    let missing = format!("base branch {} not found locally or on origin", quote_branch(base));
    if !has_origin(repo).await {
        return Err(missing);
    }
    let d = repo.to_string_lossy();
    let refspec = format!("refs/heads/{base}:{tracking}");
    let fetched = process::run_with_env(
        "git",
        &["-C", d.as_ref(), "fetch", "origin", refspec.as_str()],
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        GIT_TIMEOUT,
    )
    .await
    .map_err(|e| e.to_string())
    .and_then(|out| {
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("{} (stderr: {})", out.status, text(&out.stderr)))
        }
    });
    match fetched {
        Ok(()) if ref_exists(repo, &tracking).await => Ok(tracking),
        Ok(()) => Err(missing),
        Err(e) => Err(format!("{missing}: failed to fetch it: {e}")),
    }
}

/// Whether `rev` resolves.
async fn ref_exists(repo: &Path, rev: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", rev])
        .await
        .is_ok_and(|o| o.status.success())
}

/// Fails unless the worktree at `path` is on `branch`, removing a worktree
/// that is not so no other branch stays checked out there.
async fn verify_on_branch(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    let actual = current_branch(path).await;
    if actual.as_deref() == Ok(branch) {
        return Ok(());
    }
    let _ = remove_worktree(repo, path).await;
    match actual {
        Ok(actual) => Err(format!(
            "failed to create worktree: {} is on branch {}, not {}",
            path.display(),
            quote_branch(&actual),
            quote_branch(branch)
        )),
        Err(e) => Err(format!(
            "failed to create worktree: cannot read the branch of {}: {e}",
            path.display()
        )),
    }
}

/// Whether `path` is the top level of a checkout; a plain directory inside
/// another checkout is not.
async fn is_worktree_root(path: &Path) -> bool {
    let Ok(want) = tokio::fs::canonicalize(path).await else {
        return false;
    };
    let Ok(top) = git_ok(path, &["rev-parse", "--show-toplevel"]).await else {
        return false;
    };
    tokio::fs::canonicalize(top.trim()).await.is_ok_and(|got| got == want)
}

/// Whether a local branch exists.
pub async fn branch_exists(repo: &Path, branch: &str) -> bool {
    ref_exists(repo, &format!("refs/heads/{branch}")).await
}

/// Fetches `branch` from `origin` and creates a local tracking branch when
/// none exists.
async fn fetch_and_track(repo: &Path, branch: &str) -> Result<(), String> {
    git_ok(repo, &["fetch", "origin", branch])
        .await
        .map_err(|e| format!("failed to fetch branch {branch}: {e}"))?;
    if !branch_exists(repo, branch).await {
        track_origin_branch(repo, branch).await?;
    }
    Ok(())
}

/// Runs git against `origin` without ever prompting for credentials.
async fn git_remote(repo: &Path, args: &[&str]) -> Result<Output, String> {
    let d = repo.to_string_lossy();
    let mut full = vec!["-C", d.as_ref()];
    full.extend_from_slice(args);
    process::run_with_env("git", &full, None, &[("GIT_TERMINAL_PROMPT", "0")], GIT_TIMEOUT)
        .await
        .map_err(|e| e.to_string())
}

/// Whether `branch` is on `origin` now, asking the remote; when it is, its remote-tracking ref
/// `refs/remotes/origin/<branch>` is updated to it. No `origin` remote means `false`; an
/// unreachable remote is an error.
pub async fn fetch_origin_branch(repo: &Path, branch: &str) -> Result<bool, String> {
    if !has_origin(repo).await {
        return Ok(false);
    }
    let head = format!("refs/heads/{branch}");
    let out = git_remote(repo, &["ls-remote", "--exit-code", "--heads", "origin", head.as_str()]).await?;
    match out.status.code() {
        Some(0) => {}
        Some(2) => return Ok(false),
        _ => {
            return Err(format!(
                "git ls-remote origin failed: {} (stderr: {})",
                out.status,
                text(&out.stderr)
            ));
        }
    }
    let refspec = format!("+{head}:refs/remotes/origin/{branch}");
    let out = git_remote(repo, &["fetch", "-q", "origin", refspec.as_str()]).await?;
    if out.status.success() {
        Ok(true)
    } else {
        Err(format!(
            "git fetch origin {branch} failed: {} (stderr: {})",
            out.status,
            text(&out.stderr)
        ))
    }
}

/// Creates the local `branch` tracking `origin/<branch>` from its remote-tracking ref. A branch
/// that exists afterwards, for example one created concurrently, counts as success.
pub async fn track_origin_branch(repo: &Path, branch: &str) -> Result<(), String> {
    let upstream = format!("refs/remotes/origin/{branch}");
    match git_ok(repo, &["branch", "--track", branch, upstream.as_str()]).await {
        Ok(_) => Ok(()),
        Err(_) if branch_exists(repo, branch).await => Ok(()),
        Err(e) => Err(format!("failed to create tracking branch {branch}: {e}")),
    }
}

/// Adds a worktree on an existing branch, fetching it from `origin` when it
/// is missing locally; never creates a new branch.
pub async fn checkout_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    if !branch_exists(repo, branch).await {
        fetch_and_track(repo, branch)
            .await
            .map_err(|e| format!("branch {} not found locally or on remote: {e}", quote_branch(branch)))?;
    }
    if path.exists() {
        remove_worktree(repo, path)
            .await
            .map_err(|e| format!("failed to remove existing worktree: {e}"))?;
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("failed to create worktree directory: {e}"))?;
    }
    let p = path.to_string_lossy();
    git_ok(repo, &["worktree", "add", p.as_ref(), branch])
        .await
        .map(|_| ())
        .map_err(|e| format!("failed to create worktree for branch {branch}: {e}"))
}

/// Whether the checkout has changed: any status entry other than
/// `.sakusen-output.log`, or any commit since the branch point with `base`. A checkout
/// with no branch point (a no-worktree task) keeps the previous-commit rule
/// of [`has_meaningful_changes`].
pub async fn has_changes(dir: &Path, base: Option<&str>) -> Result<bool, String> {
    let Some(base) = base else {
        return has_meaningful_changes(dir).await;
    };
    let status = git_ok(dir, &["status", "--porcelain"]).await?;
    let dirty = status
        .lines()
        .filter_map(|l| l.get(3..))
        .any(|path| path.trim_matches('"') != ".sakusen-output.log");
    if dirty {
        return Ok(true);
    }
    let fork = git_ok(dir, &["merge-base", "HEAD", base]).await?;
    let changed = git_ok(dir, &["diff", "--name-only", &fork, "HEAD"]).await?;
    Ok(changed.lines().any(|path| path != ".sakusen-output.log"))
}

/// `git diff --stat` of the checkout against its merge base with `base`,
/// else against `HEAD~1`; no diff at all is an empty answer.
pub async fn diff_stat(dir: &Path, base: &str) -> Result<String, String> {
    match git_ok(dir, &["merge-base", base, "HEAD"]).await {
        Ok(fork) => git_ok(dir, &["diff", "--stat", fork.trim()])
            .await
            .map(|out| out.trim().to_owned())
            .map_err(|e| format!("git diff --stat failed: {e}")),
        Err(_) => Ok(git_ok(dir, &["diff", "--stat", "HEAD~1"])
            .await
            .map(|out| out.trim().to_owned())
            .unwrap_or_default()),
    }
}

/// The fast-track change check: any status entry, or any path of
/// `HEAD~1..HEAD`, other than `.sakusen-output.log`. With no `HEAD~1`, any
/// commit at all counts as a change.
pub async fn has_meaningful_changes(dir: &Path) -> Result<bool, String> {
    const NOISE: &str = ".sakusen-output.log";
    let status = git_ok(dir, &["status", "--porcelain"])
        .await
        .map_err(|e| format!("git status failed: {e}"))?;
    let dirty = status.lines().any(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        parts.len() >= 2 && parts.last().is_some_and(|f| *f != NOISE)
    });
    if dirty {
        return Ok(true);
    }
    match git_ok(dir, &["diff", "HEAD~1", "--name-only"]).await {
        Ok(changed) => Ok(changed.lines().map(str::trim).any(|p| !p.is_empty() && p != NOISE)),
        Err(_) => match git_ok(dir, &["log", "--oneline", "-1"]).await {
            Ok(log) => Ok(!log.trim().is_empty()),
            Err(_) => Ok(false),
        },
    }
}

/// Stages everything and commits it; nothing to commit is not an error.
pub async fn commit_all(dir: &Path, message: &str) -> Result<(), String> {
    git_ok(dir, &["add", "-A"])
        .await
        .map_err(|e| format!("git add failed: {e}"))?;
    let status = git_ok(dir, &["status", "--porcelain"])
        .await
        .map_err(|e| format!("git status failed: {e}"))?;
    if status.is_empty() {
        return Ok(());
    }
    git_ok(dir, &["commit", "-m", message])
        .await
        .map(|_| ())
        .map_err(|e| format!("git commit failed: {e}"))
}

/// Stages every change in the worktree.
pub async fn stage_all(dir: &Path) -> Result<(), String> {
    git_ok(dir, &["add", "-A"]).await.map(|_| ()).map_err(|e| format!("git add failed: {e}"))
}

/// The staged diff, empty when nothing is staged.
pub async fn staged_diff(dir: &Path) -> Result<String, String> {
    let out = git(dir, &["diff", "--cached"]).await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git diff --cached failed: {} (stderr: {})", out.status, text(&out.stderr)))
    }
}

/// The checkout's uncommitted changes as `<status code> <path>` entries,
/// untracked files included, leaving out paths matching the `ignore` glob
/// pathspecs.
pub async fn changed_paths(dir: &Path, ignore: &[String]) -> Result<Vec<String>, String> {
    let excludes: Vec<String> = ignore.iter().map(|p| format!(":(exclude,glob){p}")).collect();
    let mut args = vec!["status", "--porcelain"];
    if !excludes.is_empty() {
        args.extend(["--", "."]);
        args.extend(excludes.iter().map(String::as_str));
    }
    let out = git(dir, &args).await?;
    if !out.status.success() {
        return Err(format!("git status failed: {} (stderr: {})", out.status, text(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.len() >= 4)
        .filter_map(|line| Some(format!("{} {}", line.get(..2)?.trim(), line.get(3..)?)))
        .collect())
}

/// The branch the checkout has checked out, or `HEAD` when detached.
pub async fn current_branch(dir: &Path) -> Result<String, String> {
    git_ok(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await
}

/// Commits on `rev` not on `target`, and on `target` not on `rev`.
pub async fn ahead_behind(repo: &Path, target: &str, rev: &str) -> Result<(u32, u32), String> {
    let range = format!("{target}...{rev}");
    let stdout = git_ok_with(repo, &["rev-list", "--left-right", "--count", &range, "--"], QUERY_TIMEOUT).await?;
    let mut counts = stdout.split_whitespace().map(str::parse::<u32>);
    match (counts.next(), counts.next(), counts.next()) {
        (Some(Ok(behind)), Some(Ok(ahead)), None) => Ok((ahead, behind)),
        _ => Err(format!("unexpected rev-list output: {stdout}")),
    }
}

/// Whether `ancestor` is an ancestor of `descendant`.
pub async fn is_ancestor(dir: &Path, ancestor: &str, descendant: &str) -> Result<bool, String> {
    let out = git(dir, &["merge-base", "--is-ancestor", ancestor, descendant]).await?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git merge-base --is-ancestor failed: {} (stderr: {})",
            out.status,
            text(&out.stderr)
        )),
    }
}

fn quote_branch(b: &str) -> String {
    format!("{b:?}")
}

/// Reverts each commit in `root`, newest first, keeping git's messages.
/// The first failure stops the run; earlier reverts stay.
pub async fn revert_commits(root: &Path, commits: &[String]) -> Result<(), String> {
    for hash in commits.iter().rev() {
        let out = git(root, &["revert", "--no-edit", hash]).await?;
        if !out.status.success() {
            let mut output = String::from_utf8_lossy(&out.stdout).into_owned();
            output.push_str(&String::from_utf8_lossy(&out.stderr));
            return Err(format!("failed to revert commit {hash}: {}\n{output}", out.status));
        }
    }
    Ok(())
}

/// Puts a worktree on a detached HEAD.
pub async fn detach_head(worktree: &Path) -> Result<(), String> {
    git_ok(worktree, &["checkout", "--detach"])
        .await
        .map(|_| ())
        .map_err(|e| format!("failed to detach HEAD in worktree {}: {e}", worktree.display()))
}

/// Checks out `branch` in `dir`.
pub async fn checkout(dir: &Path, branch: &str) -> Result<(), String> {
    git_ok(dir, &["checkout", branch])
        .await
        .map(|_| ())
        .map_err(|e| format!("failed to checkout branch {branch} in {}: {e}", dir.display()))
}

/// The repo's default branch: `origin/HEAD`'s branch with its full name,
/// slashes kept, else `main` or `master` when one exists, else `HEAD`.
pub async fn default_branch(repo: &Path) -> String {
    if let Ok(out) = git(repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]).await
        && out.status.success()
    {
        let reference = text(&out.stdout);
        let reference = reference.trim();
        let name = reference.strip_prefix("refs/remotes/origin/").unwrap_or(reference);
        if !name.is_empty() {
            return name.to_owned();
        }
    }
    for branch in ["main", "master"] {
        if git(repo, &["rev-parse", "--verify", branch])
            .await
            .is_ok_and(|o| o.status.success())
        {
            return branch.to_owned();
        }
    }
    "HEAD".to_owned()
}

/// The status entries of the checkout other than `exclude` paths.
pub async fn dirty_paths(dir: &Path, exclude: &[&str]) -> Result<Vec<String>, String> {
    let mut args = vec!["status".to_owned(), "--porcelain".to_owned()];
    if !exclude.is_empty() {
        args.push("--".to_owned());
        args.push(".".to_owned());
        args.extend(exclude.iter().map(|p| format!(":(exclude,glob){p}")));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let status = git_ok(dir, &args)
        .await
        .map_err(|e| format!("git status failed: {e}"))?;
    Ok(status
        .lines()
        .filter_map(|l| Some(format!("{} {}", l.get(..2)?.trim(), l.get(3..)?)))
        .collect())
}

/// The subject prefix of every checkpoint commit of a task; the trailing
/// space keeps task 71 from matching task 714.
pub fn checkpoint_prefix(task_id: i64) -> String {
    format!("wip(sakusen): {task_id} ")
}

/// Commits inspected when squashing checkpoints.
const MAX_CHECKPOINT_WALK: usize = 1000;

/// Soft-resets the checkout past the unbroken first-parent run of the
/// task's single-parent checkpoint commits at HEAD, leaving their changes
/// staged; returns how many were squashed.
pub async fn squash_trailing_checkpoints(dir: &Path, task_id: i64) -> Result<usize, String> {
    let max = format!("--max-count={MAX_CHECKPOINT_WALK}");
    let log = git_ok(dir, &["log", "--first-parent", &max, "--format=%H%x1f%P%x1f%s"])
        .await
        .map_err(|e| format!("git log failed: {e}"))?;
    let prefix = checkpoint_prefix(task_id);
    let mut count = 0usize;
    let mut parent = None;
    for line in log.lines() {
        let fields: Vec<&str> = line.splitn(3, '\u{1f}').collect();
        let [_, parents, subject] = fields.as_slice() else { break };
        if !subject.starts_with(&prefix) {
            break;
        }
        let parents: Vec<&str> = parents.split_whitespace().collect();
        let [only] = parents.as_slice() else { break };
        count = count.saturating_add(1);
        parent = Some((*only).to_owned());
    }
    let Some(parent) = parent else { return Ok(0) };
    git_ok(dir, &["reset", "--soft", &parent])
        .await
        .map_err(|e| format!("git reset --soft failed: {e}"))?;
    Ok(count)
}

/// The full hash of the checkout's HEAD.
pub async fn head(dir: &Path) -> Result<String, String> {
    git_ok(dir, &["rev-parse", "HEAD"]).await
}

/// Fast-forwards the checkout's branch to `branch`.
pub async fn merge_ff_only(dir: &Path, branch: &str) -> Result<(), String> {
    git_ok(dir, &["merge", "--ff-only", branch])
        .await
        .map(|_| ())
        .map_err(|e| format!("git merge --ff-only failed: {e}"))
}

/// The full hash `branch` points at.
pub async fn branch_head(repo: &Path, branch: &str) -> Result<String, String> {
    let reference = format!("refs/heads/{branch}");
    git_ok(repo, &["rev-parse", "--verify", reference.as_str()]).await
}

/// Moves `branch` from `old` to `new`, failing when it no longer points at `old`.
pub async fn update_branch_ref(repo: &Path, branch: &str, new: &str, old: &str) -> Result<(), String> {
    let reference = format!("refs/heads/{branch}");
    git_ok(repo, &["update-ref", reference.as_str(), new, old])
        .await
        .map(|_| ())
        .map_err(|e| format!("git update-ref failed: {e}"))
}

/// The worktree of `repo` that has `branch` checked out, as git prints its path.
pub async fn worktree_with_branch(repo: &Path, branch: &str) -> Result<Option<PathBuf>, String> {
    let list = git_ok(repo, &["worktree", "list", "--porcelain"])
        .await
        .map_err(|e| format!("git worktree list failed: {e}"))?;
    Ok(find_worktree(&list, branch))
}

/// The path in `git worktree list --porcelain` output whose record has `branch` checked out.
/// Prunable records (directory gone) and bare ones (no working tree) are skipped.
fn find_worktree(list: &str, branch: &str) -> Option<PathBuf> {
    let want = format!("branch refs/heads/{branch}");
    list.split("\n\n").find_map(|record| {
        let mut path = None;
        let mut matches = false;
        for line in record.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(p);
            } else if line == want {
                matches = true;
            } else if line == "bare" || line == "prunable" || line.starts_with("prunable ") {
                return None;
            }
        }
        path.filter(|_| matches).map(PathBuf::from)
    })
}

/// Rebases the worktree's branch onto `target`. A failed rebase is left in
/// progress so its conflicts can be resolved; the caller aborts it when
/// they cannot be.
pub async fn rebase_into(dir: &Path, target: &str) -> Result<(), String> {
    git_ok(dir, &["rebase", target])
        .await
        .map(|_| ())
        .map_err(|e| format!("git rebase {target} failed: {e}"))
}

/// The files with unresolved conflicts in the checkout.
pub async fn conflicted_files(dir: &Path) -> Result<Vec<String>, String> {
    let out = git_ok(dir, &["diff", "--name-only", "--diff-filter=U"])
        .await
        .map_err(|e| format!("git diff --diff-filter=U failed: {e}"))?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Stages everything and continues an in-progress rebase, keeping each
/// commit's message without launching an editor.
pub async fn continue_rebase(dir: &Path) -> Result<(), String> {
    git_ok(dir, &["add", "-A"])
        .await
        .map_err(|e| format!("git add failed: {e}"))?;
    let d = dir.to_string_lossy();
    let out = process::run_with_env(
        "git",
        &["-C", d.as_ref(), "rebase", "--continue"],
        None,
        &[("GIT_EDITOR", "true")],
        GIT_TIMEOUT,
    )
    .await
    .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git rebase --continue failed: {} (stderr: {})",
            out.status,
            text(&out.stderr)
        ))
    }
}

/// Aborts an in-progress rebase, restoring the branch.
pub async fn abort_rebase(dir: &Path) -> Result<(), String> {
    git_ok(dir, &["rebase", "--abort"])
        .await
        .map(|_| ())
        .map_err(|e| format!("git rebase --abort failed: {e}"))
}

/// Whether the repository has a remote named `origin`.
pub async fn has_origin(repo: &Path) -> bool {
    git(repo, &["remote", "get-url", "origin"]).await.is_ok_and(|o| o.status.success())
}

/// Whether `branch` exists on `origin`: its remote-tracking ref is present, or its configured
/// upstream is the same-named branch on `origin`.
pub async fn on_origin(repo: &Path, branch: &str) -> bool {
    let tracking = format!("refs/remotes/origin/{branch}");
    if ref_exists(repo, &tracking).await {
        return true;
    }
    let remote = format!("branch.{branch}.remote");
    let merge = format!("branch.{branch}.merge");
    git_ok(repo, &["config", "--get", remote.as_str()]).await.is_ok_and(|r| r == "origin")
        && git_ok(repo, &["config", "--get", merge.as_str()])
            .await
            .is_ok_and(|m| m == format!("refs/heads/{branch}"))
}

/// Pushes `branch` to the same branch on `origin`, never prompting for credentials.
pub async fn push_to_origin(repo: &Path, branch: &str) -> Result<(), String> {
    let d = repo.to_string_lossy();
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let out = process::run_with_env(
        "git",
        &["-C", d.as_ref(), "push", "origin", &refspec],
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        GIT_TIMEOUT,
    )
    .await
    .map_err(|e| format!("git push failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git push failed: {} (stderr: {})", out.status, text(&out.stderr)))
    }
}

/// Force-deletes a branch.
pub async fn delete_branch(repo: &Path, branch: &str) -> Result<(), String> {
    git_ok(repo, &["branch", "-D", branch])
        .await
        .map(|_| ())
        .map_err(|e| format!("failed to delete branch: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), message).unwrap();
        commit_all(dir, message).await.unwrap();
    }

    #[tokio::test]
    async fn ahead_behind_counts_both_sides() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
        ] {
            git_ok(dir, args).await.unwrap();
        }
        commit(dir, "base.txt", "base").await;
        let fork = git_ok(dir, &["rev-parse", "HEAD"]).await.unwrap();
        git_ok(dir, &["branch", "same"]).await.unwrap();
        git_ok(dir, &["checkout", "-q", "-b", "task"]).await.unwrap();
        for f in ["a", "b", "c"] {
            commit(dir, f, f).await;
        }
        git_ok(dir, &["checkout", "-q", "main"]).await.unwrap();
        commit(dir, "m1", "m1").await;
        commit(dir, "m2", "m2").await;
        assert_eq!(ahead_behind(dir, "main", "refs/heads/task").await.unwrap(), (3, 2));
        git_ok(dir, &["branch", "-f", "same", "main"]).await.unwrap();
        assert_eq!(ahead_behind(dir, "main", "refs/heads/same").await.unwrap(), (0, 0));
        assert_eq!(ahead_behind(dir, "main", &fork).await.unwrap(), (0, 2));
        assert!(ahead_behind(dir, "main", "refs/heads/gone").await.is_err());
    }

    #[test]
    fn find_worktree_skips_prunable_and_bare() {
        let list = "worktree /repo\nbare\n\nworktree /gone\nHEAD 1\nbranch refs/heads/f\nprunable gitdir file points to non-existent location\n\nworktree /a\nHEAD 2\nbranch refs/heads/feature-x\n\nworktree /b\nHEAD 3\nbranch refs/heads/f\nlocked\n";
        assert_eq!(find_worktree(list, "f"), Some(PathBuf::from("/b")));
        assert_eq!(find_worktree(list, "feature"), None);
        assert_eq!(find_worktree(list, "feature-x"), Some(PathBuf::from("/a")));
    }

    #[tokio::test]
    async fn squash_stops_at_other_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
        ] {
            git_ok(dir, args).await.unwrap();
        }
        commit(dir, "base.txt", "base").await;
        commit(dir, "a.txt", "wip(sakusen): 7 s").await;
        commit(dir, "m.txt", "manual").await;
        commit(dir, "o.txt", "wip(sakusen): 71 s").await;
        commit(dir, "b.txt", "wip(sakusen): 7 t").await;
        commit(dir, "c.txt", "wip(sakusen): 7 u").await;
        assert_eq!(squash_trailing_checkpoints(dir, 71).await.unwrap(), 0);
        assert_eq!(squash_trailing_checkpoints(dir, 7).await.unwrap(), 2);
        assert_eq!(squash_trailing_checkpoints(dir, 7).await.unwrap(), 0);
        assert_eq!(dirty_paths(dir, &[]).await.unwrap(), vec!["A b.txt", "A c.txt"]);
        std::fs::write(dir.join(".sakusen-output.log"), "x").unwrap();
        assert_eq!(dirty_paths(dir, &[".sakusen-output.log"]).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn on_origin_reads_tracking_ref_or_same_named_upstream() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("origin.git");
        let dir = tmp.path().join("repo");
        std::fs::create_dir(&dir).unwrap();
        git_ok(tmp.path(), &["init", "-q", "--bare", bare.to_str().unwrap()]).await.unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["remote", "add", "origin", bare.to_str().unwrap()],
        ] {
            git_ok(&dir, args).await.unwrap();
        }
        commit(&dir, "base.txt", "base").await;
        git_ok(&dir, &["branch", "b"]).await.unwrap();
        assert!(!on_origin(&dir, "b").await);
        git_ok(&dir, &["push", "-q", "origin", "b"]).await.unwrap();
        assert!(on_origin(&dir, "b").await);
        git_ok(&dir, &["update-ref", "-d", "refs/remotes/origin/b"]).await.unwrap();
        git_ok(&dir, &["config", "branch.b.remote", "origin"]).await.unwrap();
        git_ok(&dir, &["config", "branch.b.merge", "refs/heads/b"]).await.unwrap();
        assert!(on_origin(&dir, "b").await);
        git_ok(&dir, &["branch", "c"]).await.unwrap();
        git_ok(&dir, &["config", "branch.c.remote", "origin"]).await.unwrap();
        git_ok(&dir, &["config", "branch.c.merge", "refs/heads/other"]).await.unwrap();
        assert!(!on_origin(&dir, "c").await);
        git_ok(&dir, &["remote", "add", "upstream", bare.to_str().unwrap()]).await.unwrap();
        git_ok(&dir, &["branch", "d"]).await.unwrap();
        git_ok(&dir, &["config", "branch.d.remote", "upstream"]).await.unwrap();
        git_ok(&dir, &["config", "branch.d.merge", "refs/heads/d"]).await.unwrap();
        assert!(!on_origin(&dir, "d").await);
    }

    #[tokio::test]
    async fn fetch_origin_branch_reports_present_absent_and_unreachable() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let remote = git_ok(&repo, &["rev-parse", "refs/remotes/origin/feat/x"]).await.unwrap();
        git_ok(&repo, &["update-ref", "-d", "refs/remotes/origin/feat/x"]).await.unwrap();
        assert_eq!(fetch_origin_branch(&repo, "feat/x").await, Ok(true));
        assert_eq!(
            git_ok(&repo, &["rev-parse", "refs/remotes/origin/feat/x"]).await.unwrap(),
            remote
        );
        assert_eq!(fetch_origin_branch(&repo, "nope").await, Ok(false));
        let gone = tmp.path().join("gone.git");
        git_ok(&repo, &["remote", "set-url", "origin", gone.to_str().unwrap()]).await.unwrap();
        assert!(fetch_origin_branch(&repo, "feat/x").await.is_err());
        git_ok(&repo, &["remote", "remove", "origin"]).await.unwrap();
        assert_eq!(fetch_origin_branch(&repo, "feat/x").await, Ok(false));
    }

    #[tokio::test]
    async fn track_origin_branch_creates_tracking_branch_once() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        git_ok(&repo, &["update-ref", "-d", "refs/remotes/origin/feat/x"]).await.unwrap();
        assert!(!on_origin(&repo, "feat/x").await);
        assert!(track_origin_branch(&repo, "feat/x").await.is_err());
        assert_eq!(fetch_origin_branch(&repo, "feat/x").await, Ok(true));
        track_origin_branch(&repo, "feat/x").await.unwrap();
        assert!(branch_exists(&repo, "feat/x").await);
        assert!(on_origin(&repo, "feat/x").await);
        assert_eq!(
            branch_head(&repo, "feat/x").await.unwrap(),
            git_ok(&repo, &["rev-parse", "refs/remotes/origin/feat/x"]).await.unwrap()
        );
        track_origin_branch(&repo, "feat/x").await.unwrap();
    }

    /// A repo with a bare `origin`, where `feat/x` is one commit past the base
    /// and exists only as `refs/remotes/origin/feat/x`. Returns the repo path.
    async fn origin_only_target(tmp: &Path) -> PathBuf {
        let bare = tmp.join("origin.git");
        let dir = tmp.join("repo");
        std::fs::create_dir(&dir).unwrap();
        git_ok(tmp, &["init", "-q", "--bare", bare.to_str().unwrap()]).await.unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["remote", "add", "origin", bare.to_str().unwrap()],
        ] {
            git_ok(&dir, args).await.unwrap();
        }
        commit(&dir, "base.txt", "base").await;
        git_ok(&dir, &["checkout", "-q", "-b", "feat/x"]).await.unwrap();
        commit(&dir, "x.txt", "x").await;
        git_ok(&dir, &["push", "-q", "origin", "feat/x"]).await.unwrap();
        git_ok(&dir, &["checkout", "-q", "main"]).await.unwrap();
        git_ok(&dir, &["branch", "-D", "feat/x"]).await.unwrap();
        dir
    }

    async fn assert_task_branch_from_origin(repo: &Path, wt: &Path) {
        assert_eq!(current_branch(wt).await.unwrap(), "task/slug");
        assert_eq!(
            head(wt).await.unwrap(),
            git_ok(repo, &["rev-parse", "refs/remotes/origin/feat/x"]).await.unwrap()
        );
        assert!(!branch_exists(repo, "feat/x").await);
        assert!(git_ok(repo, &["config", "--get", "branch.task/slug.merge"]).await.is_err());
    }

    #[tokio::test]
    async fn create_worktree_branches_from_origin_only_target() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let wt = tmp.path().join("wt");
        create_worktree(&repo, &wt, "task/slug", "feat/x").await.unwrap();
        assert_task_branch_from_origin(&repo, &wt).await;
    }

    #[tokio::test]
    async fn ensure_worktree_at_branches_from_origin_only_target() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let wt = tmp.path().join("wt");
        assert!(ensure_worktree_at(&repo, &wt, "task/slug", "feat/x").await.unwrap());
        assert_task_branch_from_origin(&repo, &wt).await;
    }

    #[tokio::test]
    async fn create_worktree_prefers_local_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        git_ok(&repo, &["checkout", "-q", "-b", "feat/x", "origin/feat/x"]).await.unwrap();
        commit(&repo, "y.txt", "y").await;
        let local = head(&repo).await.unwrap();
        git_ok(&repo, &["checkout", "-q", "main"]).await.unwrap();
        let wt = tmp.path().join("wt");
        create_worktree(&repo, &wt, "task/slug", "feat/x").await.unwrap();
        assert_eq!(current_branch(&wt).await.unwrap(), "task/slug");
        assert_eq!(head(&wt).await.unwrap(), local);
    }

    #[tokio::test]
    async fn create_worktree_fetches_missing_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let remote = git_ok(&repo, &["rev-parse", "refs/remotes/origin/feat/x"]).await.unwrap();
        git_ok(&repo, &["update-ref", "-d", "refs/remotes/origin/feat/x"]).await.unwrap();
        let wt = tmp.path().join("wt");
        create_worktree(&repo, &wt, "task/slug", "feat/x").await.unwrap();
        assert_eq!(head(&wt).await.unwrap(), remote);
        assert_task_branch_from_origin(&repo, &wt).await;
    }

    #[tokio::test]
    async fn create_worktree_fails_on_missing_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let wt = tmp.path().join("wt");
        let err = create_worktree(&repo, &wt, "task/slug", "nope").await.unwrap_err();
        assert!(err.starts_with("failed to create worktree"), "{err}");
        assert!(err.contains("\"nope\""), "{err}");
        assert!(!branch_exists(&repo, "task/slug").await);
    }

    #[tokio::test]
    async fn ensure_worktree_at_fails_on_missing_base_without_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        git_ok(&repo, &["remote", "remove", "origin"]).await.unwrap();
        let wt = tmp.path().join("wt");
        let err = ensure_worktree_at(&repo, &wt, "task/slug", "nope").await.unwrap_err();
        assert!(err.starts_with("failed to create worktree"), "{err}");
        assert!(err.contains("\"nope\" not found locally or on origin"), "{err}");
        assert!(!branch_exists(&repo, "task/slug").await);
    }

    #[tokio::test]
    async fn create_worktree_reuses_existing_branch_without_its_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        git_ok(&repo, &["branch", "task/slug", "main"]).await.unwrap();
        let tip = git_ok(&repo, &["rev-parse", "task/slug"]).await.unwrap();
        let wt = tmp.path().join("wt");
        create_worktree(&repo, &wt, "task/slug", "nope").await.unwrap();
        assert_eq!(current_branch(&wt).await.unwrap(), "task/slug");
        assert_eq!(head(&wt).await.unwrap(), tip);
    }

    #[tokio::test]
    async fn ensure_worktree_at_restores_existing_branch_without_its_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let wt = tmp.path().join("wt");
        git_ok(&repo, &["worktree", "add", "-q", "-b", "task/slug", wt.to_str().unwrap()]).await.unwrap();
        std::fs::remove_dir_all(&wt).unwrap();
        assert!(ensure_worktree_at(&repo, &wt, "task/slug", "nope").await.unwrap());
        assert_eq!(current_branch(&wt).await.unwrap(), "task/slug");
    }

    #[tokio::test]
    async fn ensure_worktree_at_branches_from_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let base = head(&repo).await.unwrap();
        let wt = tmp.path().join("wt");
        assert!(ensure_worktree_at(&repo, &wt, "task/slug", &base).await.unwrap());
        assert_eq!(current_branch(&wt).await.unwrap(), "task/slug");
        assert_eq!(head(&wt).await.unwrap(), base);
    }

    #[tokio::test]
    async fn verify_on_branch_removes_worktree_on_other_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = origin_only_target(tmp.path()).await;
        let wt = tmp.path().join("wt");
        git_ok(&repo, &["worktree", "add", "-q", "-b", "a", wt.to_str().unwrap()]).await.unwrap();
        verify_on_branch(&repo, &wt, "a").await.unwrap();
        let err = verify_on_branch(&repo, &wt, "b").await.unwrap_err();
        assert!(err.contains("\"a\"") && err.contains("\"b\""), "{err}");
        assert!(!wt.exists());
        assert!(branch_exists(&repo, "a").await);
    }
}
