//! Delete, dependency edits, manual start, cleanup and the project registry.

use crate::tasks::task_info_with_project;
use domain::text::quote;
use domain::instance;
use domain::task::{Status, worktree_dir_name};
use engine::scheduler::{Handle, StopMode, Stopping};
use proto::{ProjectInfo, TaskInfo};
use std::path::{Path, PathBuf};
use std::time::Duration;
use store::{Project, RemoveProjectError, Store, StoreError, Task, TaskCounts};

/// How long a delete waits for the task's run to unwind before removing
/// the row anyway.
const DELETE_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Stops a task's run, if any, and waits for it to unwind so nothing from
/// it lands after the delete.
async fn stop_quietly(scheduler: &Handle, id: i64) {
    if let Ok(Stopping::Cancelled(done)) = scheduler.stop(id, StopMode::Quiet).await {
        let _unwound = tokio::time::timeout(DELETE_STOP_TIMEOUT, done).await;
    }
}

/// `delete_task`: stops any run and deletes the row.
/// Returns the reply text, the deleted task and its project root; the
/// caller releases the task's resources there after replying. Without a
/// resolvable project nothing on disk is touched.
pub(crate) async fn delete(store: &Store, log: &crate::log::Log, scheduler: &Handle, task_id: i64) -> Result<(String, Task, Option<PathBuf>), String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    let root = match store.get_project(task.project_id).await {
        Ok(p) => Some(PathBuf::from(p.path)),
        Err(e) => {
            log.line(&format!("Warning: no project for task #{}, leaving its files in place: {e}", task.id));
            None
        }
    };
    stop_quietly(scheduler, task.id).await;
    store
        .delete_task(task.id)
        .await
        .map_err(|e| format!("failed to delete task: {e}"))?;
    Ok((format!("task #{} deleted", task.id), task, root))
}

/// `list_agents`: every agent this daemon has
/// created, in any state, working in the task's worktree or, without one,
/// its project. A deleted task's agent is left out.
pub(crate) async fn list_agents(store: &Store, scheduler: &Handle) -> Vec<proto::AgentInfo> {
    let mut agents = Vec::new();
    for agent in scheduler.agents() {
        let Ok(task) = store.get_task(agent.task_id).await else {
            continue;
        };
        let work_dir = if task.worktree_path.is_empty() {
            store.get_project(task.project_id).await.map(|p| p.path).unwrap_or_default()
        } else {
            task.worktree_path.clone()
        };
        agents.push(proto::AgentInfo {
            id: agent.task_id.to_string(),
            task_id: agent.task_id,
            input: task.input,
            work_dir,
            state: agent.state.to_owned(),
            started_at: agent.started_at,
            error: agent.error,
        });
    }
    agents
}

/// `update_dependency`.
pub(crate) async fn update_dependency(store: &Store, task_id: i64, blocked_by: i64, action: &str) -> Result<TaskInfo, String> {
    let mut blocker_status = None;
    for id in [task_id, blocked_by] {
        match store.get_task(id).await {
            Ok(t) => blocker_status = Some(t.status),
            Err(e) => return Err(format!("task #{id} not found: {e}")),
        }
    }
    match action {
        "add" => {
            // An already failed blocker would strand the task, so adding
            // one is rejected as creation does.
            if blocker_status == Some(Status::Failed) {
                return Err(crate::messages::blocker_is(blocked_by, "failed"));
            }
            let added = store
                .add_dependency(task_id, blocked_by)
                .await
                .map_err(|e| format!("failed to add dependency: {e}"))?;
            if !added {
                return Err("adding this dependency would create a cycle".to_owned());
            }
        }
        "remove" => store
            .remove_dependency(task_id, blocked_by)
            .await
            .map_err(|e| format!("failed to remove dependency: {e}"))?,
        other => return Err(format!("invalid action: {other} (must be 'add' or 'remove')")),
    }
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after dependency update: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// `start_agent`.
pub(crate) async fn start(store: &Store, scheduler: &Handle, ctx: &engine::RunContext, task_id: i64) -> Result<String, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    let claim = match task.status {
        Status::Pending => true,
        Status::AwaitingApproval | Status::Tmux => false,
        other => return Err(format!("task is not startable (status: {other})")),
    };
    if task.status == Status::Tmux {
        engine::record_paused_tmux_step_end(ctx, &task).await;
    }
    scheduler
        .start(task.id, claim)
        .await
        .map_err(|e| format!("failed to start agent: {e}"))?;
    Ok("agent started".to_owned())
}

/// Tears down a deleted task's resources: its tmux sessions, then what
/// [`release`] removes. The project row may already be gone,
/// so the session names use the root's project name.
pub(crate) async fn release_deleted(store: &Store, log: &crate::log::Log, task: &Task, root: &Path) {
    let project_name = domain::task::project_name_from_path(root);
    if let Err(e) = exec::tmux::kill_all(&domain::task::tmux_session_names(&project_name, task.id, &task.slug)).await {
        log.line(&format!("Warning: failed to kill tmux sessions for task #{}: {e}", task.id));
    }
    release(store, log, task, root).await;
}

/// Releases what a task left on disk: its worktree and branch, then its log
/// directory. Each failure is logged and the rest still runs. Returns
/// whether anything counted as cleaned.
pub(crate) async fn release(store: &Store, log: &crate::log::Log, task: &Task, root: &Path) -> bool {
    let warn = |what: &str, e: &str| log.line(&format!("Warning: failed to {what} for task #{}: {e}", task.id));
    let mut cleaned = false;
    if task.worktree && !task.worktree_path.is_empty() {
        cleanup_worktree_and_branch(store, log, task, root).await;
        cleaned = true;
    } else if task.worktree && !task.branch.is_empty() && task.checkout_branch.is_empty() {
        match branch_held_elsewhere(store, task).await {
            Ok(true) => log.line(&format!(
                "Keeping branch {} for task #{}: another task still holds it",
                task.branch, task.id
            )),
            Ok(false) => match exec::git::delete_branch(root, &task.branch).await {
                Ok(()) => cleaned = true,
                Err(e) => warn("delete branch", &e),
            },
            Err(e) => warn("check branch holders", &e.to_string()),
        }
    }
    let logs = instance::repo_logs_dir(root).join(task.id.to_string());
    match remove_dir_all(&logs).await {
        Ok(()) => cleaned = true,
        Err(e) => warn("remove log dir", &e.to_string()),
    }
    cleaned
}

/// `rm -rf`: an absent directory is not an error.
async fn remove_dir_all(path: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Another task of the project that is neither `completed` nor `failed`
/// and records the same worktree path.
async fn worktree_shared(store: &Store, task: &Task) -> Result<bool, StoreError> {
    let others = store.project_tasks(task.project_id).await?;
    Ok(others.iter().any(|o| {
        o.id != task.id
            && !matches!(o.status, Status::Completed | Status::Failed)
            && o.worktree_path.eq_ignore_ascii_case(&task.worktree_path)
    }))
}

/// Another worktree task of the project holds a branch with the same worktree
/// directory: one that is not finished, or still records a worktree path, and
/// whose branch maps to the same directory name, ignoring case.
async fn branch_held_elsewhere(store: &Store, task: &Task) -> Result<bool, StoreError> {
    let dir = worktree_dir_name(&task.branch);
    let others = store.project_tasks(task.project_id).await?;
    Ok(others.iter().any(|o| {
        o.id != task.id
            && o.worktree
            && !o.branch.is_empty()
            && (!matches!(o.status, Status::Completed | Status::Failed) || !o.worktree_path.is_empty())
            && worktree_dir_name(&o.branch).eq_ignore_ascii_case(&dir)
    }))
}

/// The cleanup outside a merge: unless another live task records
/// the same worktree, removes the worktree, then the branch Sakusen
/// created, then clears the recorded path.
async fn cleanup_worktree_and_branch(store: &Store, log: &crate::log::Log, task: &Task, root: &Path) {
    let warn = |e: &str| log.line(&format!("Warning: cleanup for task #{}: {e}", task.id));
    match worktree_shared(store, task).await {
        Ok(true) => {
            log.line(&format!(
                "Keeping worktree and branch for task #{}: another task still uses {}",
                task.id, task.worktree_path
            ));
            if let Err(e) = store.set_worktree_path(task.id, String::new()).await
                && e != StoreError::NotFound
            {
                warn(&e.to_string());
            }
            return;
        }
        Ok(false) => {}
        Err(e) => {
            warn(&e.to_string());
            return;
        }
    }
    engine::remove_task_isolated_branches(store, root, task, &|line: &str| log.line(line)).await;
    if let Err(e) = exec::git::remove_worktree(root, Path::new(&task.worktree_path)).await {
        warn(&e);
    }
    if task.checkout_branch.is_empty()
        && !task.branch.is_empty()
        && let Err(e) = exec::git::delete_branch(root, &task.branch).await
    {
        warn(&e);
    }
    // After a delete the row is gone and the write changes nothing.
    if let Err(e) = store.set_worktree_path(task.id, String::new()).await
        && e != StoreError::NotFound
    {
        warn(&e.to_string());
    }
}

/// `cleanup`.
pub(crate) async fn cleanup(store: &Store, log: &crate::log::Log, task_id: i64) -> Result<(i64, Vec<TaskInfo>), String> {
    let tasks = if task_id != 0 {
        let task = store
            .get_task(task_id)
            .await
            .map_err(|e| format!("task not found: {e}"))?;
        // An explicit task still in use is refused.
        if !matches!(task.status, Status::Completed | Status::Failed) {
            return Err(format!(
                "task #{} is {}; only completed or failed tasks can be cleaned up",
                task.id, task.status
            ));
        }
        vec![task]
    } else {
        store
            .list_tasks(store::TaskFilter::All)
            .await
            .map_err(|e| format!("failed to list tasks: {e}"))?
            .into_iter()
            .filter(|t| matches!(t.status, Status::Completed | Status::Failed))
            .collect()
    };
    let mut count = 0;
    let mut infos = Vec::new();
    for task in &tasks {
        let project = match store.get_project(task.project_id).await {
            Ok(p) => p,
            Err(e) => {
                log.line(&format!(
                    "Warning: cleanup failed for task #{}: failed to get project context: {e}",
                    task.id
                ));
                continue;
            }
        };
        if release(store, log, task, &PathBuf::from(&project.path)).await {
            count += 1;
            if let Ok(fresh) = store.get_task(task.id).await {
                infos.push(task_info_with_project(store, &fresh).await);
            }
        }
    }
    Ok((count, infos))
}

fn project_info(p: &Project, counts: TaskCounts) -> ProjectInfo {
    ProjectInfo {
        id: p.id,
        name: p.name.clone(),
        path: p.path.clone(),
        path_exists: Path::new(&p.path).is_dir(),
        tasks: counts.total,
        active_tasks: counts.active,
    }
}

/// `list_projects`.
pub(crate) async fn list_projects(store: &Store) -> Result<Vec<ProjectInfo>, String> {
    let projects = store
        .list_projects()
        .await
        .map_err(|e| format!("failed to list projects: {e}"))?;
    let counts = store
        .task_counts()
        .await
        .map_err(|e| format!("failed to count tasks: {e}"))?;
    Ok(projects
        .iter()
        .map(|p| project_info(p, counts.get(&p.id).copied().unwrap_or_default()))
        .collect())
}

/// A removed project: its details as they were, and the tasks whose disk
/// resources the caller releases after replying (empty when the directory
/// is gone).
pub(crate) struct Removed {
    pub(crate) info: ProjectInfo,
    pub(crate) tasks_removed: i64,
    pub(crate) release: Vec<Task>,
}

/// `remove_project`.
pub(crate) async fn remove_project(store: &Store, project_id: i64) -> Result<Removed, String> {
    let project = match store.get_project(project_id).await {
        Ok(p) => p,
        Err(StoreError::NotFound) => return Err(format!("project #{project_id} not found")),
        Err(e) => return Err(format!("failed to get project: {e}")),
    };
    let tasks = store
        .project_tasks(project.id)
        .await
        .map_err(|e| format!("failed to list tasks: {e}"))?;
    let active: Vec<&Task> = tasks.iter().filter(|t| !t.status.is_terminal()).collect();
    if !active.is_empty() {
        let names: Vec<String> = active
            .iter()
            .map(|t| format!("#{} {} ({})", t.id, quote(&t.title), t.status))
            .collect();
        return Err(format!(
            "project {} has {} active task(s): {} — finish, stop or delete them first",
            project.path,
            active.len(),
            names.join(", ")
        ));
    }
    let total = i64::try_from(tasks.len()).unwrap_or(i64::MAX);
    let info = project_info(&project, TaskCounts { total, active: 0 });
    match store.remove_project(project.id).await {
        Ok(()) => {}
        Err(e @ RemoveProjectError::Active(_)) => return Err(format!("project {}: {e}", project.path)),
        Err(e) => return Err(format!("failed to remove project: {e}")),
    }
    let release = if info.path_exists { tasks } else { Vec::new() };
    Ok(Removed {
        info,
        tasks_removed: total,
        release,
    })
}
