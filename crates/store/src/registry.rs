//! Removal and registry edits: task deletion, dependency
//! edges, the project registry and project removal.

use crate::tasks::{PROJECT_COLUMNS, Project, TASK_COLUMNS, Task, blocked_by, fill_lists, scan_project, scan_task};
use crate::{Store, StoreError};
use domain::task::Status;
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A project's task counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCounts {
    pub total: i64,
    /// Tasks not `completed`, `failed` or `merge-failed`.
    pub active: i64,
}

/// Why a project removal deleted nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoveProjectError {
    /// Tasks became active after the caller's check.
    #[error("project has {} active task(s): {}", .0.len(), .0.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(", "))]
    Active(Vec<i64>),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for RemoveProjectError {
    fn from(e: rusqlite::Error) -> RemoveProjectError {
        RemoveProjectError::Store(e.into())
    }
}

/// Whether `task_id` is reachable from `blocker` along blocked-by edges,
/// so adding `task_id` blocked by `blocker` would close a cycle.
fn would_cycle(conn: &Connection, task_id: i64, blocker: i64) -> Result<bool, StoreError> {
    if task_id == blocker {
        return Ok(true);
    }
    let mut seen = BTreeSet::from([blocker]);
    let mut queue = VecDeque::from([blocker]);
    while let Some(current) = queue.pop_front() {
        for dep in blocked_by(conn, current)? {
            if dep == task_id {
                return Ok(true);
            }
            if seen.insert(dep) {
                queue.push_back(dep);
            }
        }
    }
    Ok(false)
}

/// Deletes one task's rows; edges and step records cascade.
fn delete_task_rows(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute("DELETE FROM task_dependencies WHERE task_id = ?1 OR blocked_by = ?1", [id])?;
    conn.execute("DELETE FROM task_steps WHERE task_id = ?1", [id])?;
    conn.execute("DELETE FROM task_step_passes WHERE task_id = ?1", [id])?;
    // A deleted fanout parent keeps its children, unlinked.
    conn.execute(
        "UPDATE tasks SET fanout_parent_id = NULL, fanout_step = '', fanout_item = '' WHERE fanout_parent_id = ?1",
        [id],
    )?;
    conn.execute("UPDATE tasks SET follow_up_of = NULL WHERE follow_up_of = ?1", [id])?;
    conn.execute("DELETE FROM published_items WHERE task_id = ?1", [id])?;
    conn.execute("DELETE FROM task_waits_on WHERE task_id = ?1 OR child_id = ?1", [id])?;
    conn.execute("DELETE FROM task_step_contexts WHERE task_id = ?1", [id])?;
    conn.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
    Ok(())
}

fn remove_project(conn: &mut Connection, id: i64) -> Result<(), RemoveProjectError> {
    let tx = conn.transaction()?;
    tx.query_row("SELECT 1 FROM projects WHERE id = ?1", [id], |_| Ok(()))
        .map_err(StoreError::from)?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, status FROM tasks WHERE project_id = ?1 ORDER BY id")?;
        stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let active: Vec<i64> = rows
        .iter()
        .filter(|(_, s)| !Status::parse(s).is_some_and(Status::is_terminal))
        .map(|(task, _)| *task)
        .collect();
    if !active.is_empty() {
        return Err(RemoveProjectError::Active(active));
    }
    for (task, _) in &rows {
        delete_task_rows(&tx, *task)
            .map_err(|e| StoreError::Sql(format!("failed to delete task #{task}: {e}")))?;
    }
    // Its routines, then its tracks: tasks of other projects on those
    // tracks stay, detached, and child tracks lose the parent.
    tx.execute("DELETE FROM periodic_definitions WHERE project_id = ?1", [id])?;
    let own_tracks = "SELECT id FROM tracks WHERE project_id = ?1";
    tx.execute(&format!("UPDATE tasks SET track_id = NULL WHERE track_id IN ({own_tracks})"), [id])?;
    tx.execute(&format!("UPDATE tracks SET parent_id = NULL WHERE parent_id IN ({own_tracks})"), [id])?;
    tx.execute("DELETE FROM tracks WHERE project_id = ?1", [id])?;
    tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(())
}

impl Store {
    /// Deletes a task with its dependency edges in both directions and its
    /// step records.
    pub async fn delete_task(&self, id: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            delete_task_rows(&tx, id)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Adds `task_id` blocked by `blocker` unless that closes a cycle;
    /// returns false, writing nothing, on a cycle.
    pub async fn add_dependency(&self, task_id: i64, blocker: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if would_cycle(&tx, task_id, blocker)? {
                return Ok(false);
            }
            tx.execute(
                "INSERT OR IGNORE INTO task_dependencies (task_id, blocked_by) VALUES (?1, ?2)",
                params![task_id, blocker],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Removes the edge `task_id` blocked by `blocker`, if present.
    pub async fn remove_dependency(&self, task_id: i64, blocker: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "DELETE FROM task_dependencies WHERE task_id = ?1 AND blocked_by = ?2",
                params![task_id, blocker],
            )?;
            Ok(())
        })
        .await
    }

    /// Every project in ascending ID order.
    pub async fn list_projects(&self) -> Result<Vec<Project>, StoreError> {
        self.call(|conn| {
            let mut stmt = conn.prepare(&format!("SELECT {PROJECT_COLUMNS} FROM projects ORDER BY id"))?;
            let rows = stmt.query_map([], scan_project)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Task counts per project ID.
    pub async fn task_counts(&self) -> Result<BTreeMap<i64, TaskCounts>, StoreError> {
        self.call(|conn| {
            let mut stmt = conn.prepare("SELECT project_id, status FROM tasks")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut counts: BTreeMap<i64, TaskCounts> = BTreeMap::new();
            for (project, status) in rows {
                let c = counts.entry(project).or_default();
                c.total += 1;
                if !Status::parse(&status).is_some_and(Status::is_terminal) {
                    c.active += 1;
                }
            }
            Ok(counts)
        })
        .await
    }

    /// A project's tasks in ascending ID order.
    pub async fn project_tasks(&self, project_id: i64) -> Result<Vec<Task>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks WHERE project_id = ?1 ORDER BY id"
            ))?;
            let mut tasks = stmt.query_map([project_id], scan_task)?.collect::<rusqlite::Result<Vec<_>>>()?;
            for task in &mut tasks {
                fill_lists(conn, task)?;
            }
            Ok(tasks)
        })
        .await
    }

    /// Deletes a project and all its tasks in one transaction, refusing
    /// while any task is active.
    pub async fn remove_project(&self, id: i64) -> Result<(), RemoveProjectError> {
        self.call(move |conn| Ok(remove_project(conn, id))).await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewTask;
    use domain::task::Priority;

    fn new_task(project_id: i64) -> NewTask {
        NewTask {
            project_id,
            title: "t".into(),
            input: "in".into(),
            slug: String::new(),
            workflow: String::new(),
            workflow_version: None,
            branch_name: String::new(),
            target_branch: String::new(),
            target_from_follow_up: false,
            checkout_branch: String::new(),
            status: Status::Pending,
            priority: Priority::Medium,
            worktree: true,
            workdir: String::new(),
            not_before: None,
            images: Vec::new(),
            fanout_origin: None,
            track_id: None,
            periodic_id: None,
            follow_up_of: None,
            workflow_overlay: String::new(),
        }
    }

    #[tokio::test]
    async fn dependencies_projects_and_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("t.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let a = store.create_task(new_task(p.id)).await.unwrap().id;
        let b = store.create_task(new_task(p.id)).await.unwrap().id;
        let c = store.create_task(new_task(p.id)).await.unwrap().id;
        assert!(store.add_dependency(b, a).await.unwrap());
        assert!(store.add_dependency(c, b).await.unwrap());
        assert!(!store.add_dependency(a, c).await.unwrap());
        assert!(!store.add_dependency(a, a).await.unwrap());
        assert_eq!(store.get_task(c).await.unwrap().blocked_by, vec![b]);
        store.remove_dependency(c, b).await.unwrap();
        assert!(store.get_task(c).await.unwrap().blocked_by.is_empty());

        let counts = store.task_counts().await.unwrap();
        assert_eq!(counts.get(&p.id), Some(&TaskCounts { total: 3, active: 3 }));
        assert_eq!(store.remove_project(p.id).await, Err(RemoveProjectError::Active(vec![a, b, c])));
        assert_eq!(
            RemoveProjectError::Active(vec![a, b]).to_string(),
            format!("project has 2 active task(s): #{a}, #{b}")
        );

        let mut follow_up = new_task(p.id);
        follow_up.follow_up_of = Some(a);
        let f = store.create_task(follow_up).await.unwrap().id;
        assert_eq!(store.get_task(f).await.unwrap().follow_up_of, Some(a));
        store.delete_task(a).await.unwrap();
        assert!(store.get_task(b).await.unwrap().blocked_by.is_empty());
        assert_eq!(store.get_task(f).await.unwrap().follow_up_of, None);
        store.delete_task(f).await.unwrap();
        for id in [b, c] {
            store.fail_task(id, "x".into()).await.unwrap();
        }
        store.remove_project(p.id).await.unwrap();
        assert!(store.list_projects().await.unwrap().is_empty());
        assert_eq!(store.get_task(b).await, Err(StoreError::NotFound));
        assert_eq!(
            store.remove_project(p.id).await,
            Err(RemoveProjectError::Store(StoreError::NotFound))
        );
        drop(store);
        thread.join().await;
    }
}
