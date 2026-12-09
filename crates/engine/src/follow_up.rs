//! Where a follow-up lands: its origin's branch while that is unmerged, locally or on `origin`.

use crate::run::RunContext;
use config::Config;
use domain::task::Status;
use std::path::Path;
use store::Task;

/// What `origin` holds of the origin's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Remote {
    /// On `origin`; `contained` when the landed branch already holds it.
    Present { contained: bool },
    Absent,
    /// The check failed.
    Unknown(String),
}

/// What is known about a follow-up's origin when deciding where the follow-up lands.
#[derive(Debug, Clone)]
pub(crate) struct Facts {
    pub origin_branch: String,
    pub local_exists: bool,
    /// The local branch is contained in `landed`; an undecidable check is `false`.
    pub local_contained: bool,
    /// Only consulted when the local branch is missing.
    pub remote: Remote,
    /// `refs/remotes/origin/<branch>` or a same-named `origin` upstream is known locally.
    pub tracking_known: bool,
    pub landed: String,
    pub normal: String,
    pub landed_exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    UseOriginLocal,
    RecreateFromOrigin,
    Landed,
    Normal,
    Refuse(String),
}

pub(crate) fn decide(f: &Facts) -> Decision {
    if !f.origin_branch.is_empty() {
        if f.local_exists {
            if !f.local_contained {
                return Decision::UseOriginLocal;
            }
        } else {
            match &f.remote {
                Remote::Present { contained: false } => return Decision::RecreateFromOrigin,
                Remote::Unknown(cause) if f.tracking_known => return Decision::Refuse(cause.clone()),
                _ => {}
            }
        }
    }
    if f.landed != f.normal && f.landed_exists {
        Decision::Landed
    } else {
        Decision::Normal
    }
}

/// The target to persist for a follow-up whose decided base is `base`: `Some("")` clears a target
/// decided earlier that no longer applies.
pub(crate) fn target_update(task: &Task, base: &str, normal: &str) -> Option<String> {
    update_for(&task.target_branch, task.target_from_follow_up, base, normal)
}

fn update_for(target: &str, decided: bool, base: &str, normal: &str) -> Option<String> {
    if base != normal {
        Some(base.to_owned())
    } else if decided && !target.is_empty() {
        Some(String::new())
    } else {
        None
    }
}

/// Whether the local or remote-tracking `rev` is contained in `landed` or in `origin/<landed>`.
async fn contained(root: &Path, rev: &str, landed: &str) -> bool {
    exec::git::is_ancestor(root, rev, landed).await == Ok(true)
        || exec::git::is_ancestor(root, rev, &format!("refs/remotes/origin/{landed}")).await == Ok(true)
}

/// Fast-forwards a kept local `branch` to `origin/<branch>` when it is known on `origin` and only
/// behind it, so a follow-up builds on and pushes to the pull request as it is now. Best effort: a
/// diverged, checked-out or unreachable branch is left as it is. Returns whether it moved.
async fn catch_up_with_origin(root: &Path, branch: &str) -> bool {
    if !exec::git::on_origin(root, branch).await || exec::git::fetch_origin_branch(root, branch).await != Ok(true) {
        return false;
    }
    let remote = format!("refs/remotes/origin/{branch}");
    let Ok(old) = exec::git::branch_head(root, branch).await else {
        return false;
    };
    if exec::git::is_ancestor(root, &remote, &old).await != Ok(false)
        || exec::git::is_ancestor(root, &old, &remote).await != Ok(true)
        || !matches!(exec::git::worktree_with_branch(root, branch).await, Ok(None))
    {
        return false;
    }
    exec::git::update_branch_ref(root, branch, &remote, &old).await.is_ok()
}

/// The base a follow-up's new worktree branches from, re-deciding a target decided from its origin
/// and persisting the result. Errs when the origin's branch is known on `origin` but cannot be
/// resolved, rather than falling back to the base branch.
pub(crate) async fn base(ctx: &RunContext, task: &Task, cfg: &Config, root: &Path) -> Result<String, String> {
    let explicit = crate::finalize::target_branch(task, cfg);
    let Some(origin_id) = task.follow_up_of else {
        return Ok(explicit);
    };
    if !task.target_branch.is_empty() && !task.target_from_follow_up {
        return Ok(explicit);
    }
    let normal = crate::finalize::base_branch(cfg).to_owned();
    let Ok(origin) = ctx.store.get_task(origin_id).await else {
        return Ok(explicit);
    };
    let b = origin.branch.clone();
    let landed = crate::finalize::target_branch(&origin, cfg);
    let local_exists = !b.is_empty() && exec::git::branch_exists(root, &b).await;
    if local_exists && catch_up_with_origin(root, &b).await {
        (ctx.log)(&format!("Fast-forwarded branch {b} to origin/{b}"));
    }
    let local_contained = local_exists && contained(root, &b, &landed).await;
    let remote = if b.is_empty() || local_exists {
        Remote::Absent
    } else {
        match exec::git::fetch_origin_branch(root, &b).await {
            Ok(true) => Remote::Present { contained: contained(root, &format!("refs/remotes/origin/{b}"), &landed).await },
            Ok(false) => Remote::Absent,
            Err(e) => Remote::Unknown(e),
        }
    };
    let tracking_known = matches!(remote, Remote::Unknown(_)) && exec::git::on_origin(root, &b).await;
    let landed_exists = landed != normal && exec::git::branch_exists(root, &landed).await;
    let facts = Facts { origin_branch: b.clone(), local_exists, local_contained, remote, tracking_known, landed: landed.clone(), normal: normal.clone(), landed_exists };
    let refuse = |cause: &str| crate::messages::follow_up_target_unresolved(task.id, origin_id, &b, &normal, cause);
    let recreated;
    let (base, why) = match decide(&facts) {
        Decision::UseOriginLocal => (b.clone(), "is not merged"),
        Decision::RecreateFromOrigin => {
            exec::git::track_origin_branch(root, &b).await.map_err(|e| refuse(&e))?;
            recreated = format!("is not merged (its branch is on origin; recreated the local branch from origin/{b})");
            (b.clone(), recreated.as_str())
        }
        Decision::Landed => (landed, "landed there"),
        Decision::Normal => (normal.clone(), ""),
        Decision::Refuse(cause) => return Err(refuse(&cause)),
    };
    if let Some(target) = target_update(task, &base, &normal) {
        ctx.store
            .set_follow_up_target(task.id, target)
            .await
            .map_err(|e| e.to_string())?;
    }
    if base != normal {
        (ctx.log)(&format!(
            "Task #{} follows up task #{origin_id}, whose work {why}; using {base} as the target branch",
            task.id
        ));
    }
    Ok(base)
}

/// Whether a task that names an origin in `follow_up_of` still counts as pending for it.
pub(crate) fn pending(status: Status) -> bool {
    !matches!(status, Status::Completed | Status::Failed)
}

/// Where a new follow-up of `origin` is expected to land, from local state only: no fetch, no
/// branch creation. `None` means the project's base branch.
pub async fn planned_follow_up_target(origin: &Task, cfg: &Config, root: &Path) -> Option<String> {
    let landed = crate::finalize::target_branch(origin, cfg);
    let normal = crate::finalize::base_branch(cfg);
    planned_target(root, !origin.status.is_terminal(), &origin.branch, &landed, normal).await
}

async fn planned_target(root: &Path, origin_active: bool, b: &str, landed: &str, normal: &str) -> Option<String> {
    if !b.is_empty() && origin_active {
        return Some(b.to_owned());
    }
    let local_exists = !b.is_empty() && exec::git::branch_exists(root, b).await;
    let remote = if b.is_empty() || local_exists {
        Remote::Absent
    } else if exec::git::on_origin(root, b).await {
        Remote::Present { contained: contained(root, &format!("refs/remotes/origin/{b}"), landed).await }
    } else {
        Remote::Absent
    };
    let facts = Facts {
        origin_branch: b.to_owned(),
        local_exists,
        local_contained: local_exists && contained(root, b, landed).await,
        remote,
        tracking_known: false,
        landed: landed.to_owned(),
        normal: normal.to_owned(),
        landed_exists: landed != normal && exec::git::branch_exists(root, landed).await,
    };
    match decide(&facts) {
        Decision::UseOriginLocal | Decision::RecreateFromOrigin => Some(b.to_owned()),
        Decision::Landed => Some(landed.to_owned()),
        Decision::Normal | Decision::Refuse(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            origin_branch: "pr".into(),
            local_exists: false,
            local_contained: false,
            remote: Remote::Absent,
            tracking_known: false,
            landed: "main".into(),
            normal: "main".into(),
            landed_exists: true,
        }
    }

    #[test]
    fn decision_matrix() {
        let local = |contained| Facts { local_exists: true, local_contained: contained, ..facts() };
        assert_eq!(decide(&local(false)), Decision::UseOriginLocal);
        assert_eq!(decide(&local(true)), Decision::Normal);
        let landed = Facts { landed: "dev".into(), ..local(true) };
        assert_eq!(decide(&landed), Decision::Landed);
        assert_eq!(decide(&Facts { landed_exists: false, ..landed }), Decision::Normal);

        let remote = |remote, tracking_known| Facts { remote, tracking_known, ..facts() };
        assert_eq!(decide(&remote(Remote::Present { contained: false }, true)), Decision::RecreateFromOrigin);
        assert_eq!(decide(&remote(Remote::Present { contained: true }, true)), Decision::Normal);
        assert_eq!(decide(&remote(Remote::Absent, true)), Decision::Normal);
        assert_eq!(decide(&remote(Remote::Unknown("down".into()), true)), Decision::Refuse("down".into()));
        assert_eq!(decide(&remote(Remote::Unknown("down".into()), false)), Decision::Normal);

        let no_branch = Facts { origin_branch: String::new(), ..remote(Remote::Unknown("down".into()), true) };
        assert_eq!(decide(&no_branch), Decision::Normal);
    }

    async fn git(dir: &Path, args: &[&str]) {
        let out = tokio::process::Command::new("git").arg("-C").arg(dir).args(args).output().await.unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repo on `main`, one commit past branch `pr`.
    async fn repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        git(d, &["init", "-q", "-b", "main"]).await;
        git(d, &["config", "user.email", "t@example.com"]).await;
        git(d, &["config", "user.name", "t"]).await;
        git(d, &["commit", "-q", "--allow-empty", "-m", "base"]).await;
        git(d, &["branch", "pr"]).await;
        git(d, &["commit", "-q", "--allow-empty", "-m", "pr-ahead"]).await;
        tmp
    }

    #[tokio::test]
    async fn planned_target_reads_local_state() {
        let tmp = repo().await;
        let d = tmp.path();
        git(d, &["checkout", "-q", "-b", "work"]).await;
        git(d, &["commit", "-q", "--allow-empty", "-m", "w"]).await;
        git(d, &["checkout", "-q", "main"]).await;
        assert_eq!(planned_target(d, true, "later", "main", "main").await, Some("later".into()));
        assert_eq!(planned_target(d, false, "work", "main", "main").await, Some("work".into()));
        assert_eq!(planned_target(d, false, "pr", "main", "main").await, None);
        assert_eq!(planned_target(d, false, "", "main", "main").await, None);

        git(d, &["update-ref", "refs/remotes/origin/work", "work"]).await;
        git(d, &["branch", "-D", "work"]).await;
        assert_eq!(planned_target(d, false, "work", "main", "main").await, Some("work".into()));
        git(d, &["update-ref", "refs/remotes/origin/work", "main"]).await;
        assert_eq!(planned_target(d, false, "work", "main", "main").await, None);
        assert_eq!(planned_target(d, false, "gone", "main", "main").await, None);

        // Merged on the host while the local main is behind.
        git(d, &["checkout", "-q", "-b", "kept"]).await;
        git(d, &["commit", "-q", "--allow-empty", "-m", "k"]).await;
        git(d, &["checkout", "-q", "main"]).await;
        git(d, &["update-ref", "refs/remotes/origin/main", "kept"]).await;
        assert_eq!(planned_target(d, false, "kept", "main", "main").await, None);
        git(d, &["update-ref", "refs/remotes/origin/pushed", "kept"]).await;
        assert_eq!(planned_target(d, false, "pushed", "main", "main").await, None);
    }

    #[tokio::test]
    async fn kept_branch_catches_up_with_origin_only_by_fast_forward() {
        let tmp = repo().await;
        let d = tmp.path();
        let bare = tmp.path().join("origin.git");
        git(d, &["init", "-q", "--bare", bare.to_str().unwrap()]).await;
        git(d, &["remote", "add", "origin", bare.to_str().unwrap()]).await;
        git(d, &["push", "-q", "-u", "origin", "pr"]).await;
        assert!(!catch_up_with_origin(d, "pr").await, "level with origin");

        let clone = tmp.path().join("clone");
        git(d, &["clone", "-q", "-b", "pr", bare.to_str().unwrap(), clone.to_str().unwrap()]).await;
        git(&clone, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "review"]).await;
        git(&clone, &["push", "-q", "origin", "pr"]).await;
        assert!(catch_up_with_origin(d, "pr").await);
        let level = (exec::git::is_ancestor(d, "pr", "refs/remotes/origin/pr").await, exec::git::is_ancestor(d, "refs/remotes/origin/pr", "pr").await);
        assert_eq!(level, (Ok(true), Ok(true)));

        git(&clone, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "more"]).await;
        git(&clone, &["push", "-q", "origin", "pr"]).await;
        git(d, &["checkout", "-q", "pr"]).await;
        git(d, &["commit", "-q", "--allow-empty", "-m", "local"]).await;
        git(d, &["checkout", "-q", "main"]).await;
        let local = exec::git::branch_head(d, "pr").await;
        assert!(!catch_up_with_origin(d, "pr").await, "diverged");
        assert_eq!(exec::git::branch_head(d, "pr").await, local);
    }

    #[test]
    fn target_update_persists_clears_or_keeps() {
        assert_eq!(update_for("", false, "pr", "main"), Some("pr".into()));
        assert_eq!(update_for("pr", true, "pr", "main"), Some("pr".into()));
        assert_eq!(update_for("pr", true, "main", "main"), Some(String::new()));
        assert_eq!(update_for("release", false, "main", "main"), None);
        assert_eq!(update_for("", false, "main", "main"), None);
    }
}
