//! Project and task records.

use crate::{Store, StoreError};
use domain::task::{Priority, Status, project_name_from_path};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A project row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub default_priority: String,
    pub default_worktree: bool,
    /// The New Task form's saved branch mode: 0 new, 1 existing.
    pub default_branch_mode: i64,
    /// The New Task form's saved workflow.
    pub default_workflow: String,
}

/// A task row with the IDs of the tasks blocking it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub project_id: i64,
    pub track_id: Option<i64>,
    pub periodic_id: Option<i64>,
    pub title: String,
    pub input: String,
    pub slug: String,
    pub workflow: String,
    /// The stored definition the task runs.
    pub workflow_version: Option<i64>,
    pub status: Status,
    pub priority: String,
    pub step_index: i64,
    pub current_step: String,
    pub loop_iteration: i64,
    pub branch_name: String,
    pub branch: String,
    pub target_branch: String,
    /// Whether `target_branch` was decided from `follow_up_of` rather than given, so it is
    /// re-decided when the task starts.
    pub target_from_follow_up: bool,
    pub checkout_branch: String,
    pub worktree: bool,
    pub worktree_path: String,
    pub worktree_detached: bool,
    pub workdir: String,
    pub error_message: String,
    pub summary: String,
    pub step_attempts: i64,
    /// Unused by retries; kept in the schema and reset with `step_attempts`.
    pub timeout_attempts: i64,
    pub last_failure_class: String,
    pub verify_note: String,
    pub verify_fix_for: i64,
    pub blocked_by: Vec<i64>,
    /// The fanout children a parked parent waits on.
    pub waits_on: Vec<i64>,
    pub created_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub not_before: Option<Timestamp>,
    pub hibernated_at: Option<Timestamp>,
    /// The paused session's pane activity, written by the tmux monitor.
    pub tmux_activity: String,
    /// Attached image paths, in order.
    pub images: Vec<String>,
    /// The commits the task landed, oldest first.
    pub commits: Vec<String>,
    /// The fanout that spawned this task, if any.
    pub fanout_origin: Option<FanoutOrigin>,
    /// Retries this fanout child has used.
    pub fanout_attempts: i64,
    /// The origin this task follows up.
    pub follow_up_of: Option<i64>,
    /// The overlay text applied to the task's named workflow; empty when none.
    pub workflow_overlay: String,
    /// Step or branch name to the text appended to its prompt at launch.
    pub step_context: BTreeMap<String, String>,
}

/// The parent task, fanout step and item a fanout child was spawned for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanoutOrigin {
    pub parent_id: i64,
    pub step: String,
    pub item: String,
}

/// What a create writes; everything else takes its column default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub project_id: i64,
    pub title: String,
    pub input: String,
    pub slug: String,
    pub workflow: String,
    pub workflow_version: Option<i64>,
    pub branch_name: String,
    pub target_branch: String,
    /// Whether `target_branch` was decided from `follow_up_of` rather than given.
    pub target_from_follow_up: bool,
    pub checkout_branch: String,
    pub status: Status,
    pub priority: Priority,
    pub worktree: bool,
    pub workdir: String,
    pub not_before: Option<Timestamp>,
    /// Absolute image paths, in order.
    pub images: Vec<String>,
    /// Set on a fanout child.
    pub fanout_origin: Option<FanoutOrigin>,
    /// The track the task belongs to.
    pub track_id: Option<i64>,
    /// The routine that fired the task.
    pub periodic_id: Option<i64>,
    /// The origin this task follows up.
    pub follow_up_of: Option<i64>,
    /// The overlay text the task was created with; empty when none.
    pub workflow_overlay: String,
}

/// Which tasks a listing returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskFilter {
    All,
    Project(i64),
    ProjectName(String),
}

/// The task columns a field update may set.
#[derive(Debug, Clone, Copy)]
enum TaskColumn {
    Title,
    Input,
    Summary,
    Priority,
    VerifyNote,
}

impl TaskColumn {
    fn name(self) -> &'static str {
        match self {
            TaskColumn::Title => "title",
            TaskColumn::Input => "input",
            TaskColumn::Summary => "summary",
            TaskColumn::Priority => "priority",
            TaskColumn::VerifyNote => "verify_note",
        }
    }
}

pub(crate) const TASK_COLUMNS: &str = "id, project_id, track_id, periodic_id, title, input, slug, workflow, \
    status, priority, step_index, current_step, loop_iteration, branch_name, branch, \
    target_branch, checkout_branch, worktree, worktree_path, worktree_detached, workdir, \
    error_message, summary, step_attempts, last_failure_class, verify_note, verify_fix_for, \
    created_at, started_at, completed_at, not_before, hibernated_at, workflow_version, timeout_attempts, tmux_activity, \
    fanout_parent_id, fanout_step, fanout_item, fanout_attempts, follow_up_of, workflow_overlay, target_from_follow_up";

/// Listing order: `tmux` first, then newest first.
const TASK_ORDER: &str = "ORDER BY (status = 'tmux') DESC, id DESC";

fn sql_err(e: impl std::fmt::Display) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(e.to_string().into())
}

pub(crate) fn parse_time(text: &str) -> rusqlite::Result<Timestamp> {
    text.parse::<Timestamp>().map_err(sql_err)
}

pub(crate) fn opt_time(text: Option<String>) -> rusqlite::Result<Option<Timestamp>> {
    text.as_deref().map(parse_time).transpose()
}

/// Every stored time is UTC text.
pub(crate) fn time_text(t: Timestamp) -> String {
    t.to_string()
}

pub(crate) fn scan_task(row: &Row<'_>) -> rusqlite::Result<Task> {
    let status: String = row.get(8)?;
    let created: String = row.get(27)?;
    Ok(Task {
        id: row.get(0)?,
        project_id: row.get(1)?,
        track_id: row.get(2)?,
        periodic_id: row.get(3)?,
        title: row.get(4)?,
        input: row.get(5)?,
        slug: row.get(6)?,
        workflow: row.get(7)?,
        status: Status::parse(&status).ok_or_else(|| sql_err(format!("unknown status {status:?}")))?,
        priority: row.get(9)?,
        step_index: row.get(10)?,
        current_step: row.get(11)?,
        loop_iteration: row.get(12)?,
        branch_name: row.get(13)?,
        branch: row.get(14)?,
        target_branch: row.get(15)?,
        target_from_follow_up: row.get::<_, Option<bool>>(41)?.unwrap_or(false),
        checkout_branch: row.get(16)?,
        worktree: row.get(17)?,
        worktree_path: row.get(18)?,
        worktree_detached: row.get(19)?,
        workdir: row.get(20)?,
        error_message: row.get(21)?,
        summary: row.get(22)?,
        step_attempts: row.get(23)?,
        last_failure_class: row.get(24)?,
        verify_note: row.get(25)?,
        verify_fix_for: row.get(26)?,
        blocked_by: Vec::new(),
        waits_on: Vec::new(),
        created_at: parse_time(&created)?,
        started_at: opt_time(row.get(28)?)?,
        completed_at: opt_time(row.get(29)?)?,
        not_before: opt_time(row.get(30)?)?,
        hibernated_at: opt_time(row.get(31)?)?,
        workflow_version: row.get(32)?,
        timeout_attempts: row.get(33)?,
        tmux_activity: row.get(34)?,
        images: Vec::new(),
        commits: Vec::new(),
        fanout_origin: row.get::<_, Option<i64>>(35)?.map(|parent_id| -> rusqlite::Result<FanoutOrigin> {
            Ok(FanoutOrigin { parent_id, step: row.get(36)?, item: row.get(37)? })
        }).transpose()?,
        fanout_attempts: row.get(38)?,
        follow_up_of: row.get(39)?,
        workflow_overlay: row.get::<_, Option<String>>(40)?.unwrap_or_default(),
        step_context: BTreeMap::new(),
    })
}

pub(crate) fn scan_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        path: row.get(1)?,
        name: row.get(2)?,
        default_priority: row.get(3)?,
        default_worktree: row.get(4)?,
        default_branch_mode: row.get(5)?,
        default_workflow: row.get(6)?,
    })
}

pub(crate) const PROJECT_COLUMNS: &str =
    "id, path, name, default_priority, default_worktree, default_branch_mode, default_workflow";

/// Reads a task's list fields: its blockers, waits, images, commits and
/// step contexts.
pub(crate) fn fill_lists(conn: &Connection, task: &mut Task) -> Result<(), StoreError> {
    task.blocked_by = blocked_by(conn, task.id)?;
    let mut waits = conn.prepare_cached("SELECT child_id FROM task_waits_on WHERE task_id = ?1 ORDER BY child_id")?;
    task.waits_on = waits
        .query_map([task.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut stmt = conn.prepare_cached("SELECT path FROM task_images WHERE task_id = ?1 ORDER BY position")?;
    task.images = stmt
        .query_map([task.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut stmt = conn.prepare_cached("SELECT hash FROM task_commits WHERE task_id = ?1 ORDER BY position")?;
    task.commits = stmt
        .query_map([task.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut stmt = conn.prepare_cached("SELECT step_name, text FROM task_step_contexts WHERE task_id = ?1")?;
    task.step_context = stmt
        .query_map([task.id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<BTreeMap<String, String>>>()?;
    Ok(())
}

pub(crate) fn blocked_by(conn: &Connection, task_id: i64) -> Result<Vec<i64>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT blocked_by FROM task_dependencies WHERE task_id = ?1 ORDER BY blocked_by",
    )?;
    let ids = stmt
        .query_map([task_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(ids)
}

pub(crate) fn get_task(conn: &Connection, id: i64) -> Result<Task, StoreError> {
    let mut task = conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
        [id],
        scan_task,
    )?;
    fill_lists(conn, &mut task)?;
    Ok(task)
}

fn list_tasks(conn: &Connection, filter: &TaskFilter) -> Result<Vec<Task>, StoreError> {
    let (clause, arg): (&str, Option<rusqlite::types::Value>) = match filter {
        TaskFilter::All => ("", None),
        TaskFilter::Project(id) => ("WHERE project_id = ?1", Some((*id).into())),
        TaskFilter::ProjectName(name) => (
            "WHERE project_id IN (SELECT id FROM projects WHERE name = ?1)",
            Some(name.clone().into()),
        ),
    };
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks {clause} {TASK_ORDER}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = match arg {
        Some(arg) => stmt.query_map([arg], scan_task)?.collect::<rusqlite::Result<Vec<_>>>()?,
        None => stmt.query_map([], scan_task)?.collect::<rusqlite::Result<Vec<_>>>()?,
    };
    let mut tasks = rows;
    for task in &mut tasks {
        fill_lists(conn, task)?;
    }
    Ok(tasks)
}

/// The symlink-resolved absolute path, else the absolute path as given.
fn canonical_path(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    std::fs::canonicalize(&abs).unwrap_or(abs)
}

fn get_or_create_project(conn: &Connection, path: &Path) -> Result<Project, StoreError> {
    let canon = canonical_path(path);
    let canon_text = canon.to_string_lossy().into_owned();
    let query = |e: rusqlite::Error| StoreError::Sql(format!("failed to query project: {e}"));
    let found = conn
        .query_row(
            &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE path = ?1"),
            [&canon_text],
            scan_project,
        )
        .optional()
        .map_err(query)?;
    if let Some(project) = found {
        return Ok(project);
    }
    // A row stored under an alias of the same directory; the lowest ID wins.
    let mut stmt = conn
        .prepare(&format!("SELECT {PROJECT_COLUMNS} FROM projects ORDER BY id"))
        .map_err(query)?;
    let rows = stmt
        .query_map([], scan_project)
        .map_err(query)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(query)?;
    if let Some(project) = rows
        .into_iter()
        .find(|p| canonical_path(Path::new(&p.path)) == canon)
    {
        return Ok(project);
    }
    let name = project_name_from_path(&canon);
    conn.execute(
        "INSERT INTO projects (path, name) VALUES (?1, ?2)",
        params![canon_text, name],
    )
    .map_err(|e| StoreError::Sql(format!("failed to create project: {e}")))?;
    Ok(Project {
        id: conn.last_insert_rowid(),
        path: canon_text,
        name,
        default_priority: Priority::Medium.as_str().to_owned(),
        default_worktree: true,
        default_branch_mode: 0,
        default_workflow: String::new(),
    })
}

fn create_task(conn: &mut Connection, new: NewTask) -> Result<Task, StoreError> {
    let tx = conn.transaction()?;
    let id = create_task_in(&tx, &new)?;
    let task = get_task(&tx, id)?;
    tx.commit()?;
    Ok(task)
}

/// Inserts `new` and its images inside the caller's transaction; returns
/// the new ID.
pub(crate) fn create_task_in(tx: &Connection, new: &NewTask) -> Result<i64, StoreError> {
    tx.execute(
        "INSERT INTO tasks (project_id, title, input, slug, workflow, branch_name, target_branch, \
         checkout_branch, status, priority, worktree, workdir, not_before, created_at, \
         workflow_version, fanout_parent_id, fanout_step, fanout_item, track_id, periodic_id, follow_up_of, \
         workflow_overlay, target_from_follow_up) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        params![
            new.project_id,
            new.title,
            new.input,
            new.slug,
            new.workflow,
            new.branch_name,
            new.target_branch,
            new.checkout_branch,
            new.status.as_str(),
            new.priority.as_str(),
            new.worktree,
            new.workdir,
            new.not_before.map(time_text),
            time_text(Timestamp::now()),
            new.workflow_version,
            new.fanout_origin.as_ref().map(|o| o.parent_id),
            new.fanout_origin.as_ref().map(|o| o.step.clone()).unwrap_or_default(),
            new.fanout_origin.as_ref().map(|o| o.item.clone()).unwrap_or_default(),
            new.track_id,
            new.periodic_id,
            new.follow_up_of,
            new.workflow_overlay,
            new.target_from_follow_up,
        ],
    )?;
    let id = tx.last_insert_rowid();
    for (position, path) in new.images.iter().enumerate() {
        tx.execute(
            "INSERT INTO task_images (task_id, position, path) VALUES (?1, ?2, ?3)",
            params![id, i64::try_from(position).unwrap_or(i64::MAX), path],
        )?;
    }
    Ok(id)
}

impl Store {
    /// The project for `path`, created on first use.
    pub async fn get_or_create_project(&self, path: PathBuf) -> Result<Project, StoreError> {
        self.call(move |conn| get_or_create_project(conn, &path)).await
    }

    /// Saves the New Task form's defaults for a project.
    pub async fn update_project_defaults(
        &self,
        id: i64,
        worktree: bool,
        branch_mode: i64,
        workflow: String,
    ) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE projects SET default_worktree = ?1, default_branch_mode = ?2, default_workflow = ?3 WHERE id = ?4",
                params![worktree, branch_mode, workflow, id],
            )?;
            Ok(())
        })
        .await
    }

    /// The project with `id`.
    pub async fn get_project(&self, id: i64) -> Result<Project, StoreError> {
        self.call(move |conn| {
            Ok(conn.query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"),
                [id],
                scan_project,
            )?)
        })
        .await
    }

    /// Inserts a task and returns it as stored.
    pub async fn create_task(&self, new: NewTask) -> Result<Task, StoreError> {
        self.call(move |conn| create_task(conn, new)).await
    }

    /// The task with `id`, or [`StoreError::NotFound`].
    pub async fn get_task(&self, id: i64) -> Result<Task, StoreError> {
        self.call(move |conn| get_task(conn, id)).await
    }

    /// Tasks matching `filter`, `tmux` first, then newest first.
    pub async fn list_tasks(&self, filter: TaskFilter) -> Result<Vec<Task>, StoreError> {
        self.call(move |conn| list_tasks(conn, &filter)).await
    }

    /// Sets one task column; [`StoreError::NotFound`] when no task has
    /// `id`.
    async fn set_column(&self, id: i64, column: TaskColumn, value: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            let sql = format!("UPDATE tasks SET {} = ?1 WHERE id = ?2", column.name());
            match conn.execute(&sql, params![value, id])? {
                0 => Err(StoreError::NotFound),
                _ => Ok(()),
            }
        })
        .await
    }

    /// Appends a landed commit to a task's history.
    pub async fn append_commit(&self, id: i64, hash: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "INSERT INTO task_commits (task_id, position, hash)
                 SELECT ?1, COALESCE((SELECT MAX(position) + 1 FROM task_commits WHERE task_id = ?1), 0), ?2
                 WHERE EXISTS (SELECT 1 FROM tasks WHERE id = ?1)",
                params![id, hash],
            )?;
            if n == 0 { Err(StoreError::NotFound) } else { Ok(()) }
        })
        .await
    }

    /// Replaces a task's title.
    pub async fn update_title(&self, id: i64, title: String) -> Result<(), StoreError> {
        self.set_column(id, TaskColumn::Title, title).await
    }

    /// Replaces a task's input.
    pub async fn update_input(&self, id: i64, input: String) -> Result<(), StoreError> {
        self.set_column(id, TaskColumn::Input, input).await
    }

    /// Replaces a task's summary.
    pub async fn update_summary(&self, id: i64, summary: String) -> Result<(), StoreError> {
        self.set_column(id, TaskColumn::Summary, summary).await
    }

    /// Replaces a task's verify note; empty clears it.
    pub async fn set_verify_note(&self, id: i64, note: String) -> Result<(), StoreError> {
        self.set_column(id, TaskColumn::VerifyNote, note).await
    }

    /// Marks a task as the fix task of `merged`'s failed verify.
    pub async fn set_verify_fix_for(&self, id: i64, merged: i64) -> Result<(), StoreError> {
        self.call(move |conn| match conn.execute("UPDATE tasks SET verify_fix_for = ?1 WHERE id = ?2", params![merged, id])? {
            0 => Err(StoreError::NotFound),
            _ => Ok(()),
        })
        .await
    }

    /// A project's open fix task: its oldest marked task that is neither
    /// `completed` nor `failed`.
    pub async fn open_verify_fix_task(&self, project_id: i64) -> Result<Option<Task>, StoreError> {
        self.call(move |conn| {
            let id: Option<i64> = conn
                .query_row(
                    "SELECT id FROM tasks WHERE project_id = ?1 AND verify_fix_for != 0 \
                     AND status NOT IN (?2, ?3) ORDER BY created_at, id LIMIT 1",
                    params![project_id, Status::Completed.as_str(), Status::Failed.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            id.map(|id| get_task(conn, id)).transpose()
        })
        .await
    }

    /// Appends text to a task's input in one statement.
    pub async fn append_task_input(&self, id: i64, text: String) -> Result<(), StoreError> {
        self.call(move |conn| match conn.execute("UPDATE tasks SET input = input || ?1 WHERE id = ?2", params![text, id])? {
            0 => Err(StoreError::NotFound),
            _ => Ok(()),
        })
        .await
    }

    /// Replaces the stored step context of each named step; an empty
    /// text clears that step's entry. All entries are written in one
    /// transaction; [`StoreError::NotFound`] when no task has `task_id`.
    pub async fn set_step_context(
        &self,
        task_id: i64,
        entries: BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !tx.prepare("SELECT 1 FROM tasks WHERE id = ?1")?.exists([task_id])? {
                return Err(StoreError::NotFound);
            }
            for (step, text) in &entries {
                if text.is_empty() {
                    tx.execute(
                        "DELETE FROM task_step_contexts WHERE task_id = ?1 AND step_name = ?2",
                        params![task_id, step],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO task_step_contexts (task_id, step_name, text) VALUES (?1, ?2, ?3) \
                         ON CONFLICT(task_id, step_name) DO UPDATE SET text = excluded.text",
                        params![task_id, step, text],
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Sets a task's priority.
    pub async fn update_priority(&self, id: i64, priority: Priority) -> Result<(), StoreError> {
        self.set_column(id, TaskColumn::Priority, priority.as_str().to_owned()).await
    }

    /// Sets or clears the not-before time of a `pending` task; returns
    /// whether the task was pending.
    pub async fn set_pending_not_before(&self, id: i64, not_before: Option<Timestamp>) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET not_before = ?1 WHERE id = ?2 AND status = ?3",
                params![not_before.map(time_text), id, Status::Pending.as_str()],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// Moves a task from `from` to `to`; returns whether it was in `from`.
    pub async fn transition(&self, id: i64, from: Status, to: Status) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET status = ?1, hibernated_at = NULL WHERE id = ?2 AND status = ?3",
                params![to.as_str(), id, from.as_str()],
            )?;
            Ok(n > 0)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_task(project_id: i64, title: &str) -> NewTask {
        NewTask {
            project_id,
            title: title.into(),
            input: "in".into(),
            slug: title.into(),
            workflow: String::new(),
            workflow_version: None,
            branch_name: String::new(),
            target_branch: String::new(),
            target_from_follow_up: false,
            checkout_branch: String::new(),
            status: Status::Init,
            priority: Priority::High,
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
    async fn creates_reads_and_lists() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("sub/tasks.db")).await.unwrap();
        let repo = dir.path().join("repo.x");
        std::fs::create_dir(&repo).unwrap();
        let p = store.get_or_create_project(repo.clone()).await.unwrap();
        assert_eq!(p.name, "repo_x");
        assert_eq!(store.get_or_create_project(repo).await.unwrap().id, p.id);

        let a = store.create_task(new_task(p.id, "a")).await.unwrap();
        let mut nb = new_task(p.id, "b");
        let when: Timestamp = "2099-01-01T00:00:00Z".parse().unwrap();
        nb.not_before = Some(when);
        let b = store.create_task(nb).await.unwrap();
        assert_eq!(b.id, a.id + 1);
        assert_eq!(b.not_before, Some(when));
        assert_eq!(a.status, Status::Init);
        assert!(store.transition(a.id, Status::Init, Status::Pending).await.unwrap());
        assert!(!store.transition(a.id, Status::Init, Status::Pending).await.unwrap());
        assert_eq!(store.get_task(a.id).await.unwrap().status, Status::Pending);
        assert_eq!(store.get_task(99).await, Err(StoreError::NotFound));

        store.update_title(a.id, "renamed".into()).await.unwrap();
        store.update_priority(a.id, Priority::Low).await.unwrap();
        let got = store.get_task(a.id).await.unwrap();
        assert_eq!((got.title.as_str(), got.priority.as_str()), ("renamed", "low"));
        assert_eq!(store.update_input(99, "x".into()).await, Err(StoreError::NotFound));
        assert!(store.set_pending_not_before(a.id, Some(when)).await.unwrap());
        assert_eq!(store.get_task(a.id).await.unwrap().not_before, Some(when));
        assert!(store.set_pending_not_before(a.id, None).await.unwrap());
        assert!(!store.set_pending_not_before(b.id, None).await.unwrap());

        let ids: Vec<i64> = store.list_tasks(TaskFilter::All).await.unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![b.id, a.id]);
        let named = store.list_tasks(TaskFilter::ProjectName("other".into())).await.unwrap();
        assert!(named.is_empty());
        drop(store);
        thread.join().await;

        // Reopening keeps every row.
        let (store, thread) = crate::open(&dir.path().join("sub/tasks.db")).await.unwrap();
        assert_eq!(store.list_tasks(TaskFilter::Project(p.id)).await.unwrap().len(), 2);
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn keeps_the_workflow_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let plain = store.create_task(new_task(p.id, "a")).await.unwrap();
        assert_eq!(plain.workflow_overlay, "");
        let ovl = store
            .create_task(NewTask { workflow_overlay: "patch: {}\n".into(), ..new_task(p.id, "o") })
            .await
            .unwrap();
        assert_eq!(store.get_task(ovl.id).await.unwrap().workflow_overlay, "patch: {}\n");
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn step_context_replaces_clears_and_survives_resets() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let t = store.create_task(new_task(p.id, "a")).await.unwrap();
        assert!(t.step_context.is_empty());
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
        };

        store.set_step_context(t.id, map(&[("one", "x"), ("two", "y")])).await.unwrap();
        assert_eq!(store.get_task(t.id).await.unwrap().step_context, map(&[("one", "x"), ("two", "y")]));

        store.set_step_context(t.id, map(&[("one", "z")])).await.unwrap();
        assert_eq!(store.get_task(t.id).await.unwrap().step_context, map(&[("one", "z"), ("two", "y")]));

        store.set_step_context(t.id, map(&[("two", "")])).await.unwrap();
        assert_eq!(store.get_task(t.id).await.unwrap().step_context, map(&[("one", "z")]));

        assert_eq!(store.set_step_context(99, map(&[("one", "x")])).await, Err(StoreError::NotFound));

        let listed = store.list_tasks(TaskFilter::All).await.unwrap();
        assert_eq!(listed[0].step_context, map(&[("one", "z")]));

        store.reset_for_retry(t.id, 0, None, crate::DropSessions::All).await.unwrap();
        assert_eq!(store.get_task(t.id).await.unwrap().step_context, map(&[("one", "z")]));
        store.reset_for_continue(t.id, "other".into(), None, String::new()).await.unwrap();
        assert_eq!(store.get_task(t.id).await.unwrap().step_context, map(&[("one", "z")]));

        store.delete_task(t.id).await.unwrap();
        assert_eq!(store.get_task(t.id).await, Err(StoreError::NotFound));
        drop(store);
        thread.join().await;
    }
}
