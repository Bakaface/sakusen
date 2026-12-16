//! A task's branch against its target, for the TUI's branch diagram.

use crate::handlers::Handlers;
use crate::tasks;
use proto::{BranchGraph, TaskInfo};
use std::path::Path;

/// The task's branch diagram data. Git failures and timeouts yield missing
/// counts or `None`, never an error.
pub(crate) async fn get(h: &Handlers, task_id: i64) -> Result<Option<BranchGraph>, String> {
    let mut info = tasks::get(&h.store, task_id).await?;
    tasks::fill_config_fields(&h.env, &h.config_cache, std::slice::from_mut(&mut info)).await;
    let Some((branch, target)) = refs(&info) else {
        return Ok(None);
    };
    Ok(graph(Path::new(&info.project_path), branch, target, info.commits.last().map(String::as_str)).await)
}

/// The task's branch and target, or `None` when there is nothing to compare.
pub(crate) fn refs(info: &TaskInfo) -> Option<(&str, &str)> {
    // The same fallback the merge uses for an unset target.
    let target = if info.target_branch.is_empty() { "main" } else { info.target_branch.as_str() };
    let branch = info.branch.as_str();
    (!branch.is_empty() && branch != target && !info.project_path.is_empty()).then_some((branch, target))
}

/// `last` is the task's last recorded commit.
async fn graph(root: &Path, branch: &str, target: &str, last: Option<&str>) -> Option<BranchGraph> {
    let counts = exec::git::ahead_behind(root, target, &format!("refs/heads/{branch}")).await.ok();
    let landed = match last {
        Some(c) => exec::git::ahead_behind(root, target, c).await.ok().map(|(ahead, _)| ahead == 0),
        None => None,
    };
    decide(branch, target, counts, landed)
}

/// `counts` is the branch's `(ahead, behind)` when it still exists;
/// `landed` whether the task's last recorded commit is in the target.
fn decide(branch: &str, target: &str, counts: Option<(u32, u32)>, landed: Option<bool>) -> Option<BranchGraph> {
    let graph = |ahead, behind, merged| BranchGraph {
        branch: branch.to_owned(),
        target: target.to_owned(),
        ahead,
        behind,
        merged,
    };
    match (counts, landed) {
        (Some((ahead, behind)), _) => Some(graph(Some(ahead), Some(behind), landed == Some(true) && ahead == 0)),
        (None, Some(true)) => Some(graph(None, None, true)),
        (None, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::process::Command;

    #[test]
    fn refs_fall_back_to_main_and_skip_nothing_to_compare() {
        let info = |branch: &str, target: &str, path: &str| TaskInfo {
            branch: branch.into(),
            target_branch: target.into(),
            project_path: path.into(),
            ..TaskInfo::default()
        };
        assert_eq!(refs(&info("task/1", "", "/p")), Some(("task/1", "main")));
        assert_eq!(refs(&info("task/1", "dev", "/p")), Some(("task/1", "dev")));
        assert_eq!(refs(&info("", "main", "/p")), None);
        assert_eq!(refs(&info("main", "", "/p")), None);
        assert_eq!(refs(&info("dev", "dev", "/p")), None);
        assert_eq!(refs(&info("task/1", "main", "")), None);
    }

    async fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().await.unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[tokio::test]
    async fn graph_reads_the_branch_and_the_last_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]).await;
        let commit = |msg: &'static str| async move {
            git(dir, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", msg]).await;
            git(dir, &["rev-parse", "HEAD"]).await
        };
        let base = commit("base").await;
        git(dir, &["checkout", "-q", "-b", "task/1"]).await;
        let unlanded = commit("work").await;
        git(dir, &["checkout", "-q", "main"]).await;
        commit("other").await;

        let g = graph(dir, "task/1", "main", Some(&unlanded)).await.unwrap();
        assert_eq!((g.ahead, g.behind, g.merged), (Some(1), Some(1), false));
        let g = graph(dir, "gone", "main", Some(&base)).await.unwrap();
        assert_eq!((g.ahead, g.behind, g.merged), (None, None, true), "deleted, landed");
        assert_eq!(graph(dir, "gone", "main", Some(&unlanded)).await, None, "deleted, never landed");
        assert_eq!(graph(dir, "gone", "main", Some("not-a-commit")).await, None, "git error");
        assert_eq!(graph(dir, "gone", "main", None).await, None);
    }

    fn d(counts: Option<(u32, u32)>, landed: Option<bool>) -> Option<(Option<u32>, Option<u32>, bool)> {
        decide("task/1", "main", counts, landed).map(|g| {
            assert_eq!((g.branch.as_str(), g.target.as_str()), ("task/1", "main"));
            (g.ahead, g.behind, g.merged)
        })
    }

    #[test]
    fn unmerged_branch_keeps_its_counts() {
        assert_eq!(d(Some((3, 2)), None), Some((Some(3), Some(2), false)));
        assert_eq!(d(Some((3, 2)), Some(false)), Some((Some(3), Some(2), false)));
    }

    #[test]
    fn landed_branch_with_nothing_ahead_is_merged() {
        assert_eq!(d(Some((0, 4)), Some(true)), Some((Some(0), Some(4), true)));
    }

    #[test]
    fn fresh_branch_is_not_merged() {
        assert_eq!(d(Some((0, 0)), None), Some((Some(0), Some(0), false)));
        assert_eq!(d(Some((0, 1)), Some(false)), Some((Some(0), Some(1), false)));
    }

    #[test]
    fn landed_branch_with_new_commits_is_not_merged() {
        assert_eq!(d(Some((2, 0)), Some(true)), Some((Some(2), Some(0), false)));
    }

    #[test]
    fn deleted_landed_branch_is_merged_without_counts() {
        assert_eq!(d(None, Some(true)), Some((None, None, true)));
    }

    #[test]
    fn deleted_branch_that_never_landed_shows_nothing() {
        assert_eq!(d(None, Some(false)), None);
        assert_eq!(d(None, None), None);
    }
}
